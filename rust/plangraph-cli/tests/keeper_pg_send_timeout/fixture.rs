//! Keep the native daemon, storage adapter, and both poll paths above an offline driver.
use super::{kernel, run_probe, MARKER};
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use std::sync::{Arc, Mutex};

const SCHEMA: &str = "fixture";

#[derive(Debug, PartialEq, Eq)]
enum Operation {
    Snapshot(usize),
    Subscribe(usize),
    ReadMessages(usize),
    Audit(usize),
}

#[derive(Default)]
struct Trace {
    sockets: Vec<(i32, i32)>,
    operations: Vec<Operation>,
    fail_audit_on: Option<usize>,
}

/// Install a synthetic driver below the real timeout binding and run the option matrix.
pub(super) fn verify_connectors(py: Python<'_>) -> PyResult<()> {
    let trace = install_driver(py)?;
    run_probe(py, move |py| {
        let encoded_key = format!("postgresql:///{MARKER}?%74cp_user_timeout=19000");
        for (dsn, expected) in [
            (format!("dbname='{MARKER} tcp_user_timeout=3'"), 60000),
            (format!("dbname={MARKER} tcp_user_timeout=17000"), 17000),
            (format!("postgresql:///{MARKER}?tcp_user_timeout=0"), 0),
            (encoded_key, 19000),
        ] {
            exercise_connectors(py, &dsn)?;
            let actual = std::mem::take(&mut *trace.lock().unwrap());
            assert_eq!(actual.sockets, [(expected, expected); 7]);
            use Operation::*;
            assert_eq!(
                actual.operations,
                [
                    Snapshot(3),
                    Subscribe(4),
                    ReadMessages(0),
                    Audit(0),
                    Subscribe(5),
                    Snapshot(6),
                    ReadMessages(6)
                ]
            );
        }
        Ok(())
    })
}

/// Inject a synthetic transport failure and verify the fatal signal and a reopened writer.
pub(super) fn verify_recovery(py: Python<'_>) -> PyResult<()> {
    let trace = install_driver(py)?;
    run_probe(py, move |py| {
        let dsn = format!("dbname={MARKER}");
        let db = py.import("plangraph.keeper.db_pg")?;
        let options = db_options(py, &dsn)?;
        let lock = db.call_method("lock_pg", (SCHEMA,), Some(&options))?;
        let writer = db.call_method("open_pg", (SCHEMA,), Some(&options))?;
        let server = socketless_server(py, &writer, &dsn)?;
        let stopped = py.import("threading")?.call_method0("Event")?;
        server.setattr("on_fatal", stopped.getattr("set")?)?;
        writer.getattr("_raw")?.setattr("broken", true)?;
        trace.lock().unwrap().fail_audit_on = Some(1);
        let audit = ("audit_auth_failure", ("fixture write",), PyDict::new(py));
        server.call_method1("_apply_read_audits", ([audit],))?;
        assert!(writer.getattr("lost")?.extract::<bool>()?);
        assert!(stopped.call_method0("is_set")?.extract::<bool>()?);
        assert_eq!(
            server.getattr("fatal_reason")?.extract::<String>()?,
            "postgres connection lost"
        );
        writer.call_method0("close")?;
        lock.call_method0("release")?;

        let lock = db.call_method("lock_pg", (SCHEMA,), Some(&options))?;
        let writer = db.call_method("open_pg", (SCHEMA,), Some(&options))?;
        make_store(py, &writer)?.call_method1("audit_auth_failure", ("fixture restarted",))?;
        assert_eq!(trace.lock().unwrap().operations, [Operation::Audit(3)]);
        assert_eq!(trace.lock().unwrap().sockets, [(60000, 60000); 4]);
        writer.call_method0("close")?;
        lock.call_method0("release").map(drop)
    })
}

/// Receive the option at the driver boundary and read it back from the synthetic socket.
fn install_driver(py: Python<'_>) -> PyResult<Arc<Mutex<Trace>>> {
    let trace = Arc::new(Mutex::new(Trace::default()));
    let observation = Arc::clone(&trace);
    let connect = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        let options =
            py.import("psycopg.conninfo")?
                .call_method("conninfo_to_dict", args, kwargs)?;
        let requested = options
            .get_item("tcp_user_timeout")?
            .str()?
            .to_str()?
            .parse::<i32>()
            .map_err(|_| PyValueError::new_err("fixture expected an integer send timeout"))?;
        let observed = kernel::readback(requested)?;
        let index = {
            let mut trace = observation.lock().unwrap();
            let index = trace.sockets.len();
            trace.sockets.push((requested, observed));
            index
        };
        make_raw(py, args.get_item(0)?, &observation, index).map(Bound::unbind)
    })?;
    py.import("psycopg")?.setattr("connect", connect)?;
    Ok(trace)
}

/// Supply the native adapter with schema rows, a cursor, and the listener context protocol.
fn make_raw<'py>(
    py: Python<'py>,
    dsn: Bound<'py, PyAny>,
    trace: &Arc<Mutex<Trace>>,
    index: usize,
) -> PyResult<Bound<'py, PyAny>> {
    let raw = py.import("unittest.mock")?.call_method0("MagicMock")?;
    raw.getattr("__enter__")?.setattr("return_value", &raw)?;
    raw.getattr("info")?.setattr("dsn", dsn)?;
    raw.setattr("broken", false)?;
    raw.setattr("closed", false)?;
    let raw_trace = Arc::clone(trace);
    let execute = PyCFunction::new_closure(py, None, None, move |args, _| {
        execute_raw(args, &raw_trace, index)
    })?;
    raw.setattr("execute", execute)?;
    let cursor = raw.call_method0("cursor")?.call_method0("__enter__")?;
    let bound_cursor = cursor.clone().unbind();
    let cursor_trace = Arc::clone(trace);
    let execute = PyCFunction::new_closure(py, None, None, move |args, _| {
        execute_query(args, bound_cursor.bind(args.py()), &cursor_trace, index)
    })?;
    cursor.setattr("execute", execute)?;
    Ok(raw)
}

/// Model the driver replies to connection setup and record completed subscription commands.
fn execute_raw(
    args: &Bound<'_, PyTuple>,
    trace: &Mutex<Trace>,
    index: usize,
) -> PyResult<Py<PyAny>> {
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
            fetch.setattr("return_value", (true,))?
        }
        "SET lock_timeout = 5000" | "SET search_path TO \"fixture\"" => {}
        "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY" => trace
            .lock()
            .unwrap()
            .operations
            .push(Operation::Snapshot(index)),
        "LISTEN keeper_messages" => trace
            .lock()
            .unwrap()
            .operations
            .push(Operation::Subscribe(index)),
        _ => panic!("unexpected fixture setup statement: {sql}"),
    }
    Ok(cursor.unbind())
}

/// Return rows for the actual Store read and classify a synthetic failed audit write.
fn execute_query(
    args: &Bound<'_, PyTuple>,
    cursor: &Bound<'_, PyAny>,
    trace: &Mutex<Trace>,
    index: usize,
) -> PyResult<()> {
    let py = args.py();
    let sql: String = args.get_item(0)?.extract()?;
    let fetch = cursor.getattr("fetchall")?;
    match sql.as_str() {
        "SELECT 1" => {
            cursor.setattr("description", [column(py, "one")?])?;
            fetch.setattr("return_value", [(1,)])?;
        }
        "SELECT role,projects,active FROM principals WHERE name=%s" => {
            cursor.setattr("description", py.None())?;
        }
        sql if sql.contains("FROM messages m") => {
            cursor.setattr("description", [column(py, "seq")?, column(py, "body")?])?;
            fetch.setattr("return_value", [(1, "\"fixture\"")])?;
            trace
                .lock()
                .unwrap()
                .operations
                .push(Operation::ReadMessages(index));
        }
        sql if sql.starts_with("INSERT INTO audit_log(") => {
            let mut trace = trace.lock().unwrap();
            if trace.fail_audit_on == Some(index) {
                let error = py
                    .import("psycopg")?
                    .getattr("OperationalError")?
                    .call1(("synthetic lost write",))?;
                return Err(PyErr::from_value(error));
            }
            cursor.setattr("description", py.None())?;
            trace.operations.push(Operation::Audit(index));
        }
        _ => panic!("unexpected fixture cursor statement: {sql}"),
    }
    cursor.setattr("rowcount", 1)
}

/// Supply the column name expected by PgConnection's row adapter.
fn column<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let column = py.import("types")?.call_method0("SimpleNamespace")?;
    column.setattr("name", name)?;
    Ok(column)
}

/// Open all Keeper connection roles and read messages through the two request paths.
fn exercise_connectors(py: Python<'_>, dsn: &str) -> PyResult<()> {
    let db = py.import("plangraph.keeper.db_pg")?;
    let options = db_options(py, dsn)?;
    let writer = db.call_method("open_pg", (SCHEMA,), Some(&options))?;
    let lock = db.call_method("lock_pg", (SCHEMA,), Some(&options))?;
    let reader = db.call_method("open_pg", (SCHEMA,), Some(&options))?;
    let row = reader
        .call_method1("execute", ("SELECT 1",))?
        .call_method0("fetchone")?;
    assert_eq!(row.get_item(0)?.extract::<i32>()?, 1);
    reader.call_method0("close")?;
    let snapshot = db.call_method1("read_transaction", (SCHEMA, dsn))?;
    snapshot.call_method0("__enter__")?;
    snapshot.call_method1("__exit__", (py.None(), py.None(), py.None()))?;

    let server = socketless_server(py, &writer, dsn)?;
    let principal = py
        .import("plangraph.keeper.auth")?
        .call_method1("Principal", ("system", "system"))?;
    let query = PyDict::new(py);
    query.set_item("since", ["0"])?;
    query.set_item("wait_ms", ["1000"])?;
    let poll = py
        .import("plangraph.keeper.messages_poll")?
        .getattr("read_messages")?;
    let kwargs = PyDict::new(py);
    for committed in [false, true] {
        kwargs.set_item("committed", committed)?;
        let rows = poll
            .call((&server, &principal, &query), Some(&kwargs))?
            .get_item("rows")?;
        assert_eq!(rows.len()?, 1);
        assert_eq!(
            rows.get_item(0)?.get_item("body")?.extract::<String>()?,
            "fixture"
        );
    }
    lock.call_method0("release")?;
    writer.call_method0("close").map(drop)
}

/// Flow the synthetic DSN through the normal database entry points.
fn db_options<'py>(py: Python<'py>, dsn: &str) -> PyResult<Bound<'py, PyDict>> {
    let options = PyDict::new(py);
    options.set_item("dsn", dsn)?;
    options.set_item("schema", SCHEMA)?;
    Ok(options)
}

/// Use the production Store with the synthetic transport below its PgConnection.
fn make_store<'py>(py: Python<'py>, writer: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    py.import("plangraph.keeper.store")?
        .call_method1("Store", (writer,))
}

/// Allocate the real HTTP server type without starting a server or creating a listener.
fn socketless_server<'py>(
    py: Python<'py>,
    writer: &Bound<'py, PyAny>,
    dsn: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let class = py
        .import("plangraph.keeper.api")?
        .getattr("KeeperHTTPServer")?;
    let server = class.call_method1("__new__", (&class,))?;
    server.setattr("store", make_store(py, writer)?)?;
    server.setattr(
        "lock",
        py.import("plangraph.keeper.timing")?
            .call_method0("KeeperLock")?,
    )?;
    server.setattr("read_path", SCHEMA)?;
    server.setattr("read_schema", SCHEMA)?;
    server.setattr("read_dsn", dsn)?;
    server.setattr(
        "_read_audits",
        py.import("queue")?.call_method0("SimpleQueue")?,
    )?;
    server.setattr("_fatal_lock", py.import("threading")?.call_method0("Lock")?)?;
    server.setattr("fatal_reason", py.None())?;
    Ok(server)
}
