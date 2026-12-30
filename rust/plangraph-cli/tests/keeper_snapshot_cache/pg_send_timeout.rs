//! Read real libpq sockets on the existing PostgreSQL CI service without opening a listener.
mod recovery;

use pg_worker_core::test_process::{self, Streams};
use postgres::Client;
use pyo3::{
    exceptions::PyRuntimeError,
    prelude::*,
    types::{PyCFunction, PyDict},
};
use recovery::admin;
use std::{
    env,
    fmt::Write,
    io,
    mem::size_of,
    path::Path,
    process::Command,
    ptr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use url::Url;

pub(super) const NAME: &str = "connected_keeper_sockets_have_the_kernel_send_timeout";
const SCHEMA_ENV: &str = "PLANGRAPH_KEEPER_SEND_TIMEOUT_SCHEMA";
const SERVICE_ENV: &str = "PLANGRAPH_TEST_PG_DSN";

/// Exercise the embedded Keeper only against this job's disposable service.
pub(super) fn connected_keeper_sockets_have_the_kernel_send_timeout() {
    let endpoint = ci_endpoint();
    if let Some(schema) = env::var_os(SCHEMA_ENV) {
        let schema = schema.to_str().expect("fixture schema encoding");
        assert!(
            schema.strip_prefix("ksend_").is_some_and(|id| {
                !id.is_empty()
                    && id.len() <= 56
                    && id
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            }),
            "invalid fixture schema name"
        );
        Python::attach(|py| run_embedded(py, &endpoint, schema))
            .expect("socketless embedded Keeper trial");
    } else {
        let mut fixture = SchemaOwner::new(&endpoint);
        let mut child = Command::new(env::current_exe().unwrap());
        // test_process reconstructs the environment, so removals must be explicit.
        for (key, _) in env::vars_os() {
            child.env_remove(key);
        }
        for key in [
            "PATH",
            "LD_LIBRARY_PATH",
            "TMPDIR",
            "PLANGRAPH_TEST_PG_PYTHONPATH",
            "GITHUB_ACTIONS",
            "GITHUB_JOB",
            SERVICE_ENV,
        ] {
            if let Some(value) = env::var_os(key) {
                child.env(key, value);
            }
        }
        child
            .args(["--exact", NAME, "--nocapture"])
            .env(SCHEMA_ENV, &fixture.schema)
            .env("PYTHONDONTWRITEBYTECODE", "1");
        let output = test_process::execute(
            &child,
            Instant::now() + Duration::from_secs(110),
            Streams::Capture,
        )
        .expect("finish the embedded Keeper child");
        assert!(
            fixture.drop_schema().is_ok(),
            "drop the owned CI fixture schema"
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stdout.contains("postgresql://") && !stderr.contains("postgresql://"),
            "fixture DSN leaked"
        );
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{stdout}\n{stderr}"
        );
        assert!(stderr.contains("keeper: fatal: postgres connection lost"));
    }
}

/// Reject ambient database targets and use only the explicitly provisioned job service.
fn ci_endpoint() -> Url {
    assert_eq!(
        env::var("GITHUB_ACTIONS").as_deref(),
        Ok("true"),
        "requires the PostgreSQL CI service"
    );
    assert_eq!(
        env::var("GITHUB_JOB").as_deref(),
        Ok("postgres-fixtures"),
        "requires the PostgreSQL fixture job"
    );
    let dsn = pg_worker_core::test_postgres::authorized_dsn().expect("CI fixture DSN is required");
    let mut endpoint = Url::parse(&dsn).expect("invalid CI fixture URI");
    assert!(
        endpoint.scheme() == "postgresql"
            && endpoint.host_str() == Some("localhost")
            && endpoint.port().is_some_and(|port| port != 0)
            && endpoint.path() == "/keeper"
            && endpoint.username() == "postgres"
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none(),
        "expected the job's disposable localhost service"
    );
    endpoint
        .set_host(Some("127.0.0.1"))
        .expect("fixture loopback host");
    endpoint
}

/// Own the schema outside the child, including if the daemon exits the process.
struct SchemaOwner {
    admin: Client,
    schema: String,
    active: bool,
}

impl SchemaOwner {
    /// Reserve an unused schema with a name safe to interpolate in fixture SQL.
    fn new(endpoint: &Url) -> Self {
        let nonce = tempfile::tempdir().expect("fixture name nonce");
        let bytes = nonce.path().file_name().unwrap().as_encoded_bytes();
        let mut schema = String::from("ksend_");
        for byte in bytes {
            write!(schema, "{byte:02x}").expect("format fixture schema");
        }
        let mut admin = admin(endpoint);
        assert!(
            admin
                .batch_execute(&format!("CREATE SCHEMA {schema}"))
                .is_ok(),
            "reserve the owned CI fixture schema"
        );
        Self {
            admin,
            schema,
            active: true,
        }
    }

    /// Keep cleanup active until PostgreSQL confirms the drop.
    fn drop_schema(&mut self) -> Result<(), postgres::Error> {
        self.admin
            .batch_execute(&format!("DROP SCHEMA {} CASCADE", self.schema))?;
        self.active = false;
        Ok(())
    }
}

impl Drop for SchemaOwner {
    fn drop(&mut self) {
        if self.active && self.drop_schema().is_err() {
            eprintln!("could not remove the owned CI fixture schema");
        }
    }
}

/// Configure real libpq sessions without reading a password file or using TLS files.
fn fixture_dsn(endpoint: &Url, schema: &str) -> Url {
    let mut dsn = endpoint.clone();
    dsn.query_pairs_mut().extend_pairs([
        ("application_name", schema),
        ("passfile", "/dev/null"),
        ("sslmode", "disable"),
        ("gssencmode", "disable"),
        ("connect_timeout", "4"),
    ]);
    // libpq decodes percent escapes in URI options; a form-encoded plus is literal.
    let query = format!(
        "{}&options=-c%20statement_timeout%3D10000",
        dsn.query().unwrap()
    );
    dsn.set_query(Some(&query));
    dsn
}

/// Bind once, then run the real connection paths and the daemon's socketless lifecycle.
fn run_embedded(py: Python<'_>, endpoint: &Url, schema: &str) -> PyResult<()> {
    let root = tempfile::tempdir()?;
    py.import("sys")?.getattr("path")?.call_method1(
        "insert",
        (0, Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src")),
    )?;
    super::install_packages(py)?;
    let dsn = fixture_dsn(endpoint, schema);
    let config_data = PyDict::new(py);
    config_data.set_item("dsn", dsn.as_str())?;
    config_data.set_item("pg_schema", schema)?;
    let cfg = py
        .import("plangraph.keeper.config")?
        .call_method1("Config", (config_data, root.path()))?;
    let storage = py.import("plangraph.keeper.db_pg")?;
    let app = schema.to_owned();
    storage.setattr(
        "_application_name",
        PyCFunction::new_closure(py, None, None, move |_, _| app.clone())?,
    )?;
    let init = db_options(py, dsn.as_str(), schema)?;
    init.set_item("create", true)?;
    storage
        .call_method("open_pg", (cfg.getattr("db")?,), Some(&init))?
        .call_method0("close")?;

    let observation = watch_connections(py)?;
    let daemon = py.import("plangraph.keeper.daemon")?;
    let original = daemon.getattr("run")?.unbind();
    recovery::install_socketless_startup(py, &daemon)?;
    let endpoint = endpoint.clone();
    let schema = schema.to_owned();
    let exercise = PyCFunction::new_closure(py, None, None, move |args, _| {
        let cfg = args.get_item(0)?;
        verify_socket_matrix(args.py(), &dsn, &schema, &observation)?;
        recovery::verify(original.bind(args.py()), &cfg, &endpoint, &schema)?;
        Ok::<_, PyErr>(0)
    })?;
    daemon.setattr("run", exercise)?;
    let status = plangraph_cli::keeper_policy::run_keeper_daemon(&cfg, PyDict::new(py).as_any())
        .map_err(PyRuntimeError::new_err)?;
    assert_eq!(status, 0);
    Ok(())
}

#[derive(Default)]
struct Observations {
    sockets: Vec<(i32, i32)>,
    subscriptions: Vec<i32>,
}

/// Observe the actual descriptor after libpq connects and only count successful LISTENs.
fn watch_connections(py: Python<'_>) -> PyResult<Arc<Mutex<Observations>>> {
    let observations = Arc::new(Mutex::new(Observations::default()));
    let psycopg = py.import("psycopg")?;
    let original = psycopg.getattr("connect")?.unbind();
    let connections = Arc::clone(&observations);
    let connect = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let conn = original.bind(args.py()).call(args, kwargs)?;
        let timeout = socket_timeout(&conn)?;
        connections
            .lock()
            .unwrap()
            .sockets
            .push((backend_pid(&conn)?, timeout));
        Ok::<_, PyErr>(conn.unbind())
    })?;
    psycopg.setattr("connect", connect)?;
    let class = psycopg.getattr("Connection")?;
    let execute = class.getattr("execute")?.unbind();
    let subscriptions = Arc::clone(&observations);
    let subscribed = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let result = execute.bind(args.py()).call(args, kwargs)?;
        if args.len() > 1
            && args
                .get_item(1)?
                .extract::<String>()
                .is_ok_and(|sql| sql == "LISTEN keeper_messages")
        {
            subscriptions
                .lock()
                .unwrap()
                .subscriptions
                .push(backend_pid(&args.get_item(0)?)?);
        }
        Ok::<_, PyErr>(result.unbind())
    })?;
    class.setattr(
        "execute",
        py.import("functools")?
            .call_method1("partialmethod", (subscribed,))?,
    )?;
    Ok(observations)
}

/// Read the TCP option on the actual libpq socket while psycopg still owns it.
fn socket_timeout(conn: &Bound<'_, PyAny>) -> PyResult<i32> {
    let fd = conn.call_method0("fileno")?.extract()?;
    let mut timeout: libc::c_int = -1;
    let size = size_of::<libc::c_int>() as libc::socklen_t;
    let mut length = size;
    // SAFETY: the borrowed live connection owns fd and provides one integer of output space.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_USER_TIMEOUT,
            ptr::from_mut(&mut timeout).cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error().into());
    }
    assert_eq!(length, size, "TCP send timeout socket option width");
    Ok(timeout)
}

/// Read the PID as reported by this exact connection.
fn backend_pid(conn: &Bound<'_, PyAny>) -> PyResult<i32> {
    conn.getattr("info")?.getattr("backend_pid")?.extract()
}

/// Exercise all connection roles for the missing option and both explicit override cases.
fn verify_socket_matrix(
    py: Python<'_>,
    dsn: &Url,
    schema: &str,
    observation: &Mutex<Observations>,
) -> PyResult<()> {
    for (explicit, expected) in [(None, 60000), (Some("17000"), 17000), (Some("0"), 0)] {
        let mut dsn = dsn.clone();
        if let Some(explicit) = explicit {
            dsn.query_pairs_mut()
                .append_pair("tcp_user_timeout", explicit);
        }
        exercise_connectors(py, dsn.as_str(), schema)?;
        let actual = std::mem::take(&mut *observation.lock().unwrap());
        assert_eq!(
            actual
                .sockets
                .iter()
                .map(|&(_, timeout)| timeout)
                .collect::<Vec<_>>(),
            [expected; 7]
        );
        assert_eq!(
            actual.subscriptions,
            [actual.sockets[4].0, actual.sockets[5].0]
        );
    }
    Ok(())
}

/// Supply options to the regular PostgreSQL adapter.
fn db_options<'py>(py: Python<'py>, dsn: &str, schema: &str) -> PyResult<Bound<'py, PyDict>> {
    let options = PyDict::new(py);
    options.set_item("dsn", dsn)?;
    options.set_item("schema", schema)?;
    Ok(options)
}

/// Drive writer, lock, ordinary read, snapshot, and both message polling modes.
fn exercise_connectors(py: Python<'_>, dsn: &str, schema: &str) -> PyResult<()> {
    let db = py.import("plangraph.keeper.db_pg")?;
    let options = db_options(py, dsn, schema)?;
    let writer = db.call_method("open_pg", ("fixture",), Some(&options))?;
    let lock = db.call_method("lock_pg", ("fixture",), Some(&options))?;
    let reader = db.call_method("open_pg", ("fixture",), Some(&options))?;
    assert_read(&reader)?;
    reader.call_method0("close")?;
    let snapshot = db.call_method1("read_transaction", (schema, dsn))?;
    let read = assert_read(&snapshot.call_method0("__enter__")?);
    snapshot.call_method1("__exit__", (py.None(), py.None(), py.None()))?;
    read?;
    let store = py
        .import("plangraph.keeper.store")?
        .call_method1("Store", (&writer,))?;
    let server = recovery::socketless_server(&store, py.None().bind(py), schema, dsn)?;
    let query = PyDict::new(py);
    query.set_item("since", ["0"])?;
    query.set_item("wait_ms", ["1"])?;
    let kwargs = PyDict::new(py);
    let poll = py
        .import("plangraph.keeper.messages_poll")?
        .getattr("read_messages")?;
    let principal = server.getattr("system")?;
    for committed in [false, true] {
        kwargs.set_item("committed", committed)?;
        let rows = poll
            .call((&server, &principal, &query), Some(&kwargs))?
            .get_item("rows")?;
        assert_eq!(rows.len()?, 0);
    }
    lock.call_method0("release")?;
    writer.call_method0("close").map(drop)
}

/// Make the actual connection complete a simple read through Keeper's adapter.
fn assert_read(conn: &Bound<'_, PyAny>) -> PyResult<()> {
    let row = conn
        .call_method1("execute", ("SELECT 1",))?
        .call_method0("fetchone")?;
    assert_eq!(row.get_item(0)?.extract::<i32>()?, 1);
    Ok(())
}
