use super::{keeper_postgres, message_http};
use pg_worker_core::test_process::{self, Streams};
use pyo3::{
    exceptions::PyAssertionError,
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::Value;
use std::{
    process::Command,
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(10);
const CHILD: &str = "PG_MESSAGES_WAIT_TEST_CHILD";

/// A configured poll rereads a real commit through independent read-only sessions.
#[test]
fn keeper_messages_wait_configured_postgres() {
    exercise("keeper_messages_wait_configured_postgres", false);
}

/// A legacy poll rereads a real commit on the writer's PostgreSQL connection.
#[test]
fn keeper_messages_wait_legacy_postgres() {
    exercise("keeper_messages_wait_legacy_postgres", true);
}

/// Isolate the interpreter's patched callables and stderr, and bound the entire fixture.
fn exercise(name: &str, legacy: bool) {
    if std::env::var_os(CHILD).is_none() {
        let Some(postgres) = keeper_postgres::command() else {
            return;
        };
        let selector = format!("messages_wait::{name}");
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", &selector, "--nocapture"])
            .env(CHILD, "1");
        for (key, value) in postgres.get_envs() {
            if let Some(value) = value {
                child.env(key, value);
            } else {
                child.env_remove(key);
            }
        }
        let output = test_process::execute(
            &child,
            Instant::now() + Duration::from_secs(60),
            Streams::Capture,
        )
        .expect("run isolated message-wait test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{selector}\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }

    Python::attach(|py| {
        let result = with_database(py, legacy).unwrap_or_else(|error| {
            error.print(py);
            panic!("message-wait fixture failed (legacy={legacy})");
        });
        assert_eq!(result.status, 200, "{}\n{}", result.payload, result.stderr);
        assert_eq!(result.payload["rows"][0]["seq"], 1);
        assert_eq!(result.reads.len(), 2, "{:?}", result.reads);
        assert!(result.reads[0].sequences.is_empty(), "{:?}", result.reads);
        assert_eq!(result.reads[1].sequences, [1]);
        for read in &result.reads {
            assert_eq!(read.shared, legacy, "{read:?}");
        }
        if !legacy {
            assert_ne!(result.reads[0].backend_pid, result.reads[1].backend_pid);
        }
        message_http::check_timing(result.stderr.lines());
    });
}

#[derive(Debug)]
struct Read {
    shared: bool,
    backend_pid: i64,
    sequences: Vec<i64>,
}

struct Poll {
    status: u16,
    payload: Value,
    reads: Vec<Read>,
    stderr: String,
}

/// Give each case its own migrated schema and drop it even when a request errors.
fn with_database(py: Python<'_>, legacy: bool) -> PyResult<Poll> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("keeper.db");
    let path = path.to_str().expect("UTF-8 fixture path");
    let dsn = std::env::var("PG_DSN").expect("isolated test DSN");
    let options = PyDict::new(py);
    options.set_item("create", true)?;
    options.set_item("dsn", &dsn)?;
    let conn = py
        .import("plangraph.keeper.db")?
        .call_method("open_db", (path,), Some(&options))?;
    let result = (|| {
        let token: String = py
            .import("plangraph.keeper.auth")?
            .call_method1(
                "add_principal",
                (
                    &conn,
                    "router",
                    "router",
                    py.import("builtins")?.call_method0("list")?,
                ),
            )?
            .extract()?;
        let server = server(&conn, if legacy { None } else { Some(path) }, &dsn)?;
        poll(&server, &conn, token)
    })();
    let cleanup = (|| {
        let sql = py.import("psycopg.sql")?;
        let schema = sql.call_method1("Identifier", (conn.getattr("schema")?,))?;
        let drop_schema = sql
            .call_method1("SQL", ("DROP SCHEMA {} CASCADE",))?
            .call_method1("format", (schema,))?;
        conn.getattr("_raw")?
            .call_method1("execute", (drop_schema,))?;
        Ok::<_, PyErr>(())
    })();
    conn.call_method0("close")?;
    cleanup?;
    result
}

/// Bind the real Keeper read-store method without starting listeners or the snapshot worker.
fn server<'py>(
    conn: &Bound<'py, PyAny>,
    read_path: Option<&str>,
    dsn: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let py = conn.py();
    let server = message_http::namespace(py)?;
    let api = py.import("plangraph.keeper.api")?;
    let types = py.import("types")?;
    let store = py
        .import("plangraph.keeper.store")?
        .call_method1("Store", (conn,))?;
    server.setattr("store", store)?;
    server.setattr(
        "lock",
        py.import("plangraph.keeper.timing")?
            .call_method0("KeeperLock")?,
    )?;
    server.setattr("read_path", read_path)?;
    server.setattr("read_dsn", dsn)?;
    server.setattr("read_schema", conn.getattr("schema")?)?;
    server.setattr(
        "_read_audits",
        py.import("queue")?.call_method0("SimpleQueue")?,
    )?;
    server.setattr(
        "read_store",
        types.call_method1(
            "MethodType",
            (
                api.getattr("KeeperHTTPServer")?.getattr("read_store")?,
                &server,
            ),
        )?,
    )?;
    let snapshot = message_http::namespace(py)?;
    snapshot.setattr(
        "mark",
        py.import("threading")?
            .call_method0("Event")?
            .getattr("set")?,
    )?;
    server.setattr("snapshot_writer", snapshot)?;
    Ok(server)
}

/// Forward every Store.messages call and record the connection and returned sequences.
fn observe<'py>(
    conn: &Bound<'py, PyAny>,
    reads: Arc<Mutex<Vec<Read>>>,
) -> PyResult<Bound<'py, PyCFunction>> {
    let py = conn.py();
    let writer = conn.clone().unbind();
    let original = py
        .import("plangraph.keeper.store")?
        .getattr("Store")?
        .getattr("messages")?
        .unbind();
    PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        let conn = args.get_item(0)?.getattr("conn")?;
        let rows = original.bind(py).call(args, kwargs)?;
        let sequences = rows
            .try_iter()?
            .map(|row| row?.get_item("seq")?.extract())
            .collect::<PyResult<_>>()?;
        let read = Read {
            shared: conn.is(writer.bind(py)),
            backend_pid: conn
                .getattr("_raw")?
                .getattr("info")?
                .getattr("backend_pid")?
                .extract()?,
            sequences,
        };
        reads.lock().unwrap().push(read);
        Ok::<_, PyErr>(rows.unbind())
    })
}

/// Pause at the fallback wait seam until the authenticated writer has committed its POST.
fn poll(server: &Bound<'_, PyAny>, conn: &Bound<'_, PyAny>, token: String) -> PyResult<Poll> {
    let py = server.py();
    let timing = py.import("plangraph.keeper.timing")?;
    let poll = py.import("plangraph.keeper.messages_poll")?;
    let stack = py.import("contextlib")?.call_method0("ExitStack")?;
    let patch = py.import("unittest.mock")?.getattr("patch")?;
    let stderr = py.import("io")?.call_method0("StringIO")?;
    let itertools = py.import("itertools")?;
    let timing_ticks = itertools.call_method1("count", (1.0, 0.001))?;
    let reads = Arc::new(Mutex::new(Vec::new()));
    let options = PyDict::new(py);
    options.set_item("autospec", true)?;
    options.set_item("side_effect", observe(conn, reads.clone())?)?;
    let store = server.getattr("store")?.get_type();
    let threading = py.import("threading")?;
    let (pause, paused) = mpsc::sync_channel(1);
    let (complete, completed) = mpsc::channel::<Result<(), String>>();
    let completed = Mutex::new(completed);
    let start = pause.clone();
    let sleep = PyCFunction::new_closure(py, None, None, move |args, _| {
        start
            .try_send(true)
            .map_err(|_| PyAssertionError::new_err("poll slept more than once"))?;
        args.py()
            .detach(|| completed.lock().unwrap().recv_timeout(DEADLINE))
            .map_err(|_| {
                PyAssertionError::new_err("writer failed to finish while the poll was paused")
            })?
            .map_err(PyAssertionError::new_err)
    })?;
    let poll_time = message_http::namespace(py)?;
    poll_time.setattr("sleep", sleep)?;
    let poll_ticks = itertools.call_method1("count", (1.0, 0.001))?;
    poll_time.setattr("monotonic", poll_ticks.getattr("__next__")?)?;
    let result = (|| {
        let seams = [
            (timing.as_any(), "clock", timing_ticks.getattr("__next__")?),
            (poll.as_any(), "time", poll_time),
            (
                poll.as_any(),
                "_LISTEN_SEMAPHORE",
                threading.call_method1("BoundedSemaphore", (0,))?,
            ),
        ];
        for (module, attr, replacement) in seams {
            stack.call_method1(
                "enter_context",
                (patch.call_method1("object", (module, attr, replacement))?,),
            )?;
        }
        stack.call_method1(
            "enter_context",
            (patch.call_method("object", (&store, "messages"), Some(&options))?,),
        )?;
        let redirect = py
            .import("contextlib")?
            .call_method1("redirect_stderr", (&stderr,))?;
        stack.call_method1("enter_context", (redirect,))?;

        let writer_server = server.clone().unbind();
        let writer_token = token.clone();
        let paused = Mutex::new(paused);
        let writer = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            if matches!(
                py.detach(|| paused.lock().unwrap().recv_timeout(DEADLINE)),
                Ok(true)
            ) {
                let result =
                    post(writer_server.bind(py), &writer_token).map_err(|error| error.to_string());
                let _ = complete.send(result);
            }
        })?;
        let thread_args = PyDict::new(py);
        thread_args.set_item("target", writer)?;
        thread_args.set_item("daemon", true)?;
        let worker = threading.call_method("Thread", (), Some(&thread_args))?;
        worker.call_method0("start")?;
        let response = message_http::request(
            server,
            &token,
            "GET",
            "/v1/messages?since=0&wait_ms=1000",
            "",
        );
        let _ = pause.try_send(false);
        worker.call_method1("join", (DEADLINE.as_secs_f64(),))?;
        if worker.call_method0("is_alive")?.is_truthy()? {
            return Err(PyAssertionError::new_err(
                "writer exceeded its join deadline",
            ));
        }
        response
    })();
    stack.call_method0("close")?;
    let (status, payload) = result?;
    let stderr = stderr.call_method0("getvalue")?.extract()?;
    let reads = std::mem::take(&mut *reads.lock().unwrap());
    Ok(Poll {
        status,
        payload,
        reads,
        stderr,
    })
}

/// Acquire the actual request lock with a deadline and send a real message POST.
fn post(server: &Bound<'_, PyAny>, token: &str) -> PyResult<()> {
    let lock = server.getattr("lock")?;
    if !lock
        .call_method1("acquire", (true, DEADLINE.as_secs_f64()))?
        .is_truthy()?
    {
        return Err(PyAssertionError::new_err(
            "writer could not acquire the request lock",
        ));
    }
    let response = message_http::request(
        server,
        token,
        "POST",
        "/v1/post_message",
        r#"{"from":"relay","to":"keeper","body":{}}"#,
    );
    lock.call_method0("release")?;
    let (status, payload) = response?;
    if status != 200 || payload["row"]["seq"] != 1 {
        return Err(PyAssertionError::new_err(format!(
            "POST returned {status}: {payload}"
        )));
    }
    Ok(())
}
