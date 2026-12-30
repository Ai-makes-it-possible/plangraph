//! Exercise the PostgreSQL connectors through the native Keeper daemon binding.
#![cfg(target_os = "linux")]

use pg_worker_core::{test_postgres, test_process};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::{
    io,
    net::{Shutdown, TcpListener, TcpStream},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const CHILD: &str = "PLANGRAPH_KEEPER_SEND_TIMEOUT_TEST_CHILD";
const MARKER: &str = "send-timeout-fixture-marker";

/// Give each test its own interpreter and strip inherited database settings.
fn isolated(name: &str) -> Option<Output> {
    if std::env::var_os(CHILD).is_some() {
        return None;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // test_process forwards explicit removals when reconstructing the environment.
    for (key, _) in std::env::vars_os() {
        command.env_remove(key);
    }
    command
        .args(["--exact", name, "--nocapture"])
        .env("PYTHONPATH", root.join("src"))
        .env(CHILD, "1")
        .env("PYTHONDONTWRITEBYTECODE", "1");
    for key in ["PATH", "PG_BIN", "TMPDIR", "PLANGRAPH_TEST_PG_PYTHONPATH"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    Some(checked_output(&command))
}

/// Require the isolated test to finish without revealing its synthetic DSN.
fn checked_output(command: &Command) -> Output {
    let output = test_process::execute(
        command,
        Instant::now() + Duration::from_secs(120),
        test_process::Streams::Capture,
    )
    .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stdout.contains(MARKER) && !stderr.contains(MARKER),
        "fixture DSN leaked"
    );
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "{stdout}\n{stderr}"
    );
    output
}

/// Test the real launcher with inherited libpq and Keeper settings in a synthetic parent.
#[test]
fn fixture_child_discards_inherited_database_settings() {
    const NAME: &str = "fixture_child_discards_inherited_database_settings";
    const PARENT: &str = "PLANGRAPH_KEEPER_SEND_TIMEOUT_TEST_PARENT";
    let settings = [
        ("PGTARGETSESSIONATTRS", "standby"),
        ("PG_DSN", "synthetic-unused"),
    ];
    if std::env::var_os(CHILD).is_some() {
        for (name, _) in settings {
            assert!(std::env::var_os(name).is_none(), "inherited {name}");
        }
    } else if std::env::var_os(PARENT).is_some() {
        isolated(NAME).expect("launch the sanitized child");
    } else {
        checked_output(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture"])
                .env(PARENT, "1")
                .envs(settings),
        );
    }
}

/// Load Keeper with fixture dependencies and a synthetic application name.
fn packages(py: Python<'_>) -> PyResult<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let extras = std::env::var_os("PLANGRAPH_TEST_PG_PYTHONPATH");
    let version = py.import("sys")?.getattr("version_info")?;
    let (major, minor): (u8, u8) = (
        version.get_item(0)?.extract()?,
        version.get_item(1)?.extract()?,
    );
    let venv = root.join(format!(".venv/lib/python{major}.{minor}/site-packages"));
    let site = py.import("site")?;
    for path in extras.iter().flat_map(std::env::split_paths).chain([venv]) {
        site.call_method1("addsitedir", (path,))?;
    }
    let name = PyCFunction::new_closure(py, None, None, |_, _| MARKER)?;
    py.import("plangraph.keeper.db_pg")?
        .setattr("_application_name", name)
}

/// Install the production bindings, then drive the connection paths before serving.
fn run_probe(
    py: Python<'_>,
    probe: impl for<'a> Fn(Python<'a>) -> PyResult<()> + Send + Sync + 'static,
) -> PyResult<()> {
    let daemon = py.import("plangraph.keeper.daemon")?;
    let run = PyCFunction::new_closure(py, None, None, move |args, _| {
        probe(args.py())?;
        Ok::<_, PyErr>(0)
    })?;
    daemon.setattr("run", run)?;
    let config = py.import("types")?.call_method0("SimpleNamespace")?;
    config.setattr("_data", PyDict::new(py))?;
    let status = plangraph_cli::keeper_policy::run_keeper_daemon(&config, PyDict::new(py).as_any())
        .map_err(pyo3::exceptions::PyRuntimeError::new_err)?;
    assert_eq!(status, 0);
    Ok(())
}

/// Open the real write, advisory lock, ordinary read, committed read and LISTEN paths.
fn exercise_connectors(py: Python<'_>, dsn: &str, schema: &str) -> PyResult<()> {
    let db = py.import("plangraph.keeper.db_pg")?;
    let options = PyDict::new(py);
    options.set_item("dsn", dsn)?;
    options.set_item("schema", schema)?;
    let writer = db.call_method("open_pg", ("fixture",), Some(&options))?;
    let lock = db.call_method("lock_pg", ("fixture",), Some(&options))?;
    let reader = db.call_method("open_pg", ("fixture",), Some(&options))?;
    reader.call_method1("execute", ("SELECT 1",))?;
    reader.call_method0("close")?;
    let snapshot = db.call_method1("read_transaction", (schema, dsn))?;
    snapshot.call_method0("__enter__")?;
    snapshot.call_method1("__exit__", (py.None(), py.None(), py.None()))?;
    let server = py.import("unittest.mock")?.call_method0("MagicMock")?;
    server.getattr("store")?.setattr("conn", &writer)?;
    server
        .getattr("store")?
        .getattr("messages")?
        .setattr("return_value", [1])?;
    let query = PyDict::new(py);
    query.set_item("since", ["0"])?;
    query.set_item("wait_ms", ["1000"])?;
    let messages = py
        .import("plangraph.keeper.messages_poll")?
        .getattr("read_messages")?;
    messages.call1((&server, py.None(), &query))?;
    server.setattr("read_schema", schema)?;
    server.setattr("read_dsn", dsn)?;
    let view = server
        .getattr("read_store")?
        .call0()?
        .call_method0("__enter__")?;
    view.getattr("messages")?.setattr("return_value", [1])?;
    let committed = PyDict::new(py);
    committed.set_item("committed", true)?;
    messages.call((&server, py.None(), &query), Some(&committed))?;
    lock.call_method0("release")?;
    writer.call_method0("close").map(|_| ())
}

/// Return the schema and advisory-lock row shapes consumed by the real PG adapter.
fn fixture_execute(args: &Bound<'_, pyo3::types::PyTuple>) -> PyResult<Py<PyAny>> {
    let py = args.py();
    let sql: String = args.get_item(0)?.extract()?;
    let cursor = py.import("unittest.mock")?.call_method0("Mock")?;
    let fetch = cursor.getattr("fetchone")?;
    match sql.as_str() {
        "SELECT to_regclass('schema_migrations') IS NOT NULL, to_regclass('items') IS NOT NULL" => {
            fetch.setattr("return_value", (true, true))?;
        }
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations" => {
            let latest = py.import("plangraph.keeper.schema_pg")?.getattr("LATEST")?;
            fetch.setattr("return_value", (latest,))?;
        }
        "SELECT pg_try_advisory_lock(%s, hashtext(%s))" => {
            fetch.setattr("return_value", (true,))?;
        }
        "SET lock_timeout = 5000"
        | "SET search_path TO \"fixture\""
        | "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
        | "LISTEN keeper_messages" => {}
        _ => panic!("unexpected fixture statement: {sql}"),
    }
    Ok(cursor.unbind())
}

/// Observe the options delivered to psycopg, including both DSN forms and explicit zero.
#[test]
fn every_keeper_postgres_connector_preserves_dsn_override() {
    if let Some(output) = isolated("every_keeper_postgres_connector_preserves_dsn_override") {
        assert!(String::from_utf8_lossy(&output.stderr).contains("tcp_user_timeout_ms=60000"));
        return;
    }
    Python::attach(|py| -> PyResult<()> {
        packages(py)?;
        let psycopg = py.import("psycopg")?;
        let observed = Arc::new(Mutex::new(Vec::new()));
        let observations = observed.clone();
        let connect = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let py = args.py();
            let parser = py.import("psycopg.conninfo")?;
            let options = parser.call_method("conninfo_to_dict", args, kwargs)?;
            let timeout = options.call_method1("get", ("tcp_user_timeout",))?;
            observations
                .lock()
                .unwrap()
                .push(timeout.str()?.to_string_lossy().into_owned());
            let raw = py.import("unittest.mock")?.call_method0("MagicMock")?;
            let execute =
                PyCFunction::new_closure(py, None, None, |args, _| fixture_execute(args))?;
            raw.setattr("execute", execute)?;
            raw.getattr("__enter__")?.setattr("return_value", &raw)?;
            raw.getattr("info")?.setattr("dsn", args.get_item(0)?)?;
            Ok::<_, PyErr>(raw.unbind())
        })?;
        psycopg.setattr("connect", connect)?;
        run_probe(py, move |py| {
            let encoded_key = format!("postgresql:///{MARKER}?%74cp_user_timeout=19000");
            for (options, expected) in [
                (format!("dbname='{MARKER} tcp_user_timeout=3'"), "60000"),
                (format!("dbname={MARKER} tcp_user_timeout=17000"), "17000"),
                (format!("postgresql:///{MARKER}?tcp_user_timeout=0"), "0"),
                (encoded_key, "19000"),
            ] {
                exercise_connectors(py, &options, "fixture")?;
                let seen = std::mem::take(&mut *observed.lock().unwrap());
                assert_eq!(seen, [expected; 6]);
            }
            Ok(())
        })
    })
    .unwrap();
}

/// Read the socket directory from the disposable cluster's libpq DSN.
fn fixture_socket_dir(dsn: &str) -> PathBuf {
    let parameters: postgres::Config = dsn.parse().expect("fixture DSN");
    let [postgres::config::Host::Unix(directory)] = parameters.get_hosts() else {
        panic!("fixture DSN must select one Unix socket directory");
    };
    directory.clone()
}

/// A hostless libpq URI has a percent-encoded Unix socket path in its query.
#[test]
fn disposable_fixture_dsn_decodes_unix_socket_directory() {
    // test_postgres::socket_dsn encodes every directory byte, including spaces and plus signs.
    let dsn =
        "postgresql://postgres@/keeper?host=%2F%74%6D%70%2F%70%67%6B%65%65%70%65%72%2D%61%20%2B%62";
    assert_eq!(fixture_socket_dir(dsn), Path::new("/tmp/pgkeeper-a +b"));
}

/// Expose the private Unix-socket fixture through an ephemeral TCP loopback port.
fn tcp_fixture() -> (test_postgres::Fixture, PathBuf, String) {
    let tools = test_postgres::tools(&std::env::var_os("PATH").unwrap_or_default())
        .expect("disposable PostgreSQL tools required: initdb, postgres, pg_isready, createdb");
    let cluster =
        test_postgres::Fixture::start(&tools, Instant::now() + Duration::from_secs(90), |path| {
            let mut command = Command::new(path);
            command.env("PGPASSFILE", "/dev/null");
            command
        })
        .expect("start owned PostgreSQL fixture");
    let socket_dir = fixture_socket_dir(cluster.dsn());
    let socket = socket_dir.join(".s.PGSQL.5432");
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    // The relay is confined to this test's child process.
    thread::spawn(move || {
        for tcp in listener.incoming() {
            relay(tcp.unwrap(), UnixStream::connect(&socket).unwrap());
        }
    });
    let dsn = format!("postgresql://postgres@{address}/keeper?sslmode=disable&connect_timeout=2&passfile=/dev/null&application_name={MARKER}");
    (cluster, socket_dir, dsn)
}

/// Bridge one session, propagating EOF in both directions, including backend termination.
fn relay(mut tcp: TcpStream, mut unix: UnixStream) {
    let (mut from_tcp, mut to_unix) = (tcp.try_clone().unwrap(), unix.try_clone().unwrap());
    thread::spawn(move || {
        let _ = io::copy(&mut from_tcp, &mut to_unix);
        let _ = to_unix.shutdown(Shutdown::Write);
    });
    thread::spawn(move || {
        let _ = io::copy(&mut unix, &mut tcp);
        let _ = tcp.shutdown(Shutdown::Write);
    });
}

/// Read the exact libpq socket option while psycopg still owns the descriptor.
fn socket_timeout(connection: &Bound<'_, PyAny>) -> PyResult<libc::c_int> {
    let fd = connection.call_method0("fileno")?.extract()?;
    let mut timeout: libc::c_int = -1;
    let mut size = std::mem::size_of_val(&timeout) as libc::socklen_t;
    // psycopg still owns the open descriptor, and the kernel writes at most `size` bytes.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_USER_TIMEOUT,
            (&mut timeout as *mut libc::c_int).cast(),
            &mut size,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(timeout)
}

/// Check the real sockets for each role before any business statement can run.
#[test]
fn connected_keeper_sockets_have_the_kernel_send_timeout() {
    if let Some(output) = isolated("connected_keeper_sockets_have_the_kernel_send_timeout") {
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains("keeper: fatal: postgres connection lost"));
        return;
    }
    let (_cluster, socket_dir, dsn) = tcp_fixture();
    Python::attach(|py| -> PyResult<()> {
        packages(py)?;
        let run = py
            .import("plangraph.keeper.daemon")?
            .getattr("run")?
            .unbind();
        let db = py.import("plangraph.keeper.db_pg")?;
        let options = PyDict::new(py);
        options.set_item("create", true)?;
        options.set_item("dsn", &dsn)?;
        options.set_item("schema", "fixture")?;
        db.call_method("open_pg", ("fixture",), Some(&options))?
            .call_method0("close")?;
        let psycopg = py.import("psycopg")?;
        let original = psycopg.getattr("connect")?.unbind();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let sockets = observed.clone();
        let connect = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let conn = original.bind(args.py()).call(args, kwargs)?;
            sockets.lock().unwrap().push(socket_timeout(&conn)?);
            Ok::<_, PyErr>(conn.unbind())
        })?;
        psycopg.setattr("connect", connect)?;
        run_probe(py, move |py| {
            for (dsn, expected) in [
                (dsn.clone(), 60000),
                (format!("{dsn}&tcp_user_timeout=17000"), 17000),
                (format!("{dsn}&tcp_user_timeout=0"), 0),
            ] {
                exercise_connectors(py, &dsn, "fixture")?;
                assert_eq!(
                    std::mem::take(&mut *observed.lock().unwrap()),
                    [expected; 6]
                );
            }
            verify_recovery(run.bind(py), &dsn, &socket_dir)
        })
    })
    .unwrap();
}

/// Drive the real daemon's fatal shutdown and re-open the lock and writer on the next run.
fn verify_recovery(run: &Bound<'_, PyAny>, dsn: &str, socket: &Path) -> PyResult<()> {
    let py = run.py();
    let root = tempfile::tempdir()?;
    let data = PyDict::new(py);
    data.set_item(
        "dsn",
        format!("{dsn}&options=-c%20statement_timeout%3D10000"),
    )?;
    data.set_item("pg_schema", "fixture")?;
    data.set_item("port", 0)?;
    let config = py
        .import("plangraph.keeper.config")?
        .call_method1("Config", (data, root.path()))?;
    let socket = socket.to_owned();
    let lose = PyCFunction::new_closure(py, None, None, move |args, _| {
        let server = args.get_item(0)?;
        let writer = server.getattr("store")?.getattr("conn")?;
        let pid = writer
            .getattr("_raw")?
            .getattr("info")?
            .getattr("backend_pid")?
            .extract()?;
        let connect = || {
            postgres::Config::new()
                .host_path(&socket)
                .user("postgres")
                .dbname("keeper")
                .connect(postgres::NoTls)
                .unwrap()
        };
        let mut locker = connect();
        locker
            .batch_execute("BEGIN; LOCK TABLE fixture.audit_log IN ACCESS EXCLUSIVE MODE")
            .unwrap();
        let admin = connect();
        let killer = thread::spawn(move || terminate_blocked_write(admin, pid));
        server.getattr("_read_audits")?.call_method1(
            "put",
            ([(
                "audit_auth_failure",
                ("fixture write",),
                PyDict::new(args.py()),
            )],),
        )?;
        args.py().detach(|| killer.join().unwrap());
        Ok::<_, PyErr>(())
    })?;
    let ready = PyDict::new(py);
    ready.set_item("ready", lose)?;
    assert_eq!(run.call((&config,), Some(&ready))?.extract::<i32>()?, 75);
    let restarted = PyCFunction::new_closure(py, None, None, |args, _| {
        let server = args.get_item(0)?;
        server
            .getattr("store")?
            .call_method1("audit_auth_failure", ("fixture restarted",))?;
        server.call_method0("on_fatal")?; // Set the normal stop event after the successful write.
        Ok::<_, PyErr>(())
    })?;
    ready.set_item("ready", restarted)?;
    assert_eq!(run.call((&config,), Some(&ready))?.extract::<i32>()?, 0);
    Ok(())
}

/// Terminate the owned backend once its write is waiting on the fixture lock.
fn terminate_blocked_write(mut admin: postgres::Client, pid: i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        test_process::checkpoint(deadline)
            .expect("Keeper audit write did not reach the fixture lock");
        let terminated = admin
            .query_opt(
                "SELECT pg_terminate_backend(pid, 2000) FROM pg_stat_activity WHERE pid = $1
                 AND wait_event_type = 'Lock' AND query LIKE 'INSERT INTO audit_log%'",
                &[&pid],
            )
            .unwrap();
        if let Some(terminated) = terminated {
            assert!(terminated.get::<_, bool>(0));
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}
