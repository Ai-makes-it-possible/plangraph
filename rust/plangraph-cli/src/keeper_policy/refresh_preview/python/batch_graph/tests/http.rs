//! Count whole graph reads across the HTTP lock, including the first daemon batch.
use super::{fixture, install, Interpreter};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

#[derive(Clone, Copy)]
enum Case {
    Slice,
    Oversight,
    OversightRelease,
    UnsupportedKey,
    Startup,
}

#[test]
/// A slice parent lineage query must leave the graph available for the next op.
fn slice_creates_keep_the_prefetched_graph() {
    check("slice_creates_keep_the_prefetched_graph", Case::Slice);
}

#[test]
/// Neither oversight gate should fetch the graph under the HTTP lock.
fn cold_oversight_uses_the_prefetch_before_and_after_begin() {
    check(
        "cold_oversight_uses_the_prefetch_before_and_after_begin",
        Case::Oversight,
    );
}

#[test]
/// A release after prefetch must prevent a stale refusal from using the denied budget.
fn oversight_rechecks_a_prefetched_refusal_after_release() {
    check(
        "oversight_rechecks_a_prefetched_refusal_after_release",
        Case::OversightRelease,
    );
}

#[test]
/// The original header refusal still applies and opens no graph reader.
fn unsupported_idempotency_key_does_no_graph_io() {
    check(
        "unsupported_idempotency_key_does_no_graph_io",
        Case::UnsupportedKey,
    );
}

#[test]
/// A request can arrive before the daemon invokes its ready callback.
fn first_daemon_batch_has_hooks_before_ready() {
    check("first_daemon_batch_has_hooks_before_ready", Case::Startup);
}

/// Isolate hooks and verify the production binding order at the daemon entry.
fn check(name: &str, case: Case) {
    let Some(interpreter) = interpreter_with(module_path!(), name, |child| {
        child.env_remove("PG_DSN").env_remove("PG_SCHEMA");
    }) else {
        return;
    };
    if matches!(case, Case::Startup) {
        check_startup(&interpreter);
    } else {
        install(&interpreter).unwrap();
        Python::attach(|py| request(py, case)).unwrap();
    }
}

/// Execute a request as soon as the Python daemon entry is called, before ready.
fn check_startup(interpreter: &Interpreter) {
    Python::attach(|py| {
        let daemon = py.import("plangraph.keeper.daemon")?;
        let run = PyCFunction::new_closure(py, None, None, |args, _| -> PyResult<i32> {
            request(args.py(), Case::Startup)?;
            Ok(0)
        })?;
        daemon.setattr("run", run)
    })
    .unwrap();
    let config = interpreter
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    config.set("_data", &interpreter.dict().unwrap()).unwrap();
    assert_eq!(
        interpreter.run_daemon(&config, &interpreter.dict().unwrap()),
        Ok(0)
    );
}

/// Drive the real handler and Store with a cold cache and count SQL on both connections.
fn request(py: Python<'_>, case: Case) -> PyResult<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("keeper.db");
    let raw = fixture::open_sqlite(py, &path)?;
    let router = fixture::router(&raw)?;
    fixture::seed(&raw, 12, 2)?;
    let lock = py.import("threading")?.call_method0("RLock")?;
    let writer = fixture::Counted::new(&raw, Some(&lock))?;
    let store = fixture::store(&raw)?;
    let read_conn = fixture::connect_sqlite(py, &path)?;
    let reader = fixture::Counted::new(&read_conn, Some(&lock))?;
    let read_view = fixture::store(&reader.connection)?.unbind();
    let opens = Arc::new(AtomicUsize::new(0));
    let read_opens = Arc::clone(&opens);
    let read_store = PyCFunction::new_closure(py, None, None, move |args, _| {
        read_opens.fetch_add(1, Ordering::Relaxed);
        args.py()
            .import("contextlib")?
            .call_method1("nullcontext", (read_view.bind(args.py()),))
            .map(Bound::unbind)
    })?;
    let schema = "fixture".into_pyobject(py)?.into_any();
    let handler = make_handler(&store, &lock, &schema, read_store.as_any())?;
    let headers = PyDict::new(py);
    if matches!(case, Case::UnsupportedKey) {
        headers.set_item("Idempotency-Key", "fixture-retry")?;
    }
    handler.setattr("headers", headers)?;
    let (principal, body, expected) = match case {
        Case::Slice => {
            let ops: Vec<_> = ["SLICE1", "SLICE2"]
                .into_iter()
                .map(|id| {
                    let mut item = fixture::definition(id);
                    item["slice_parent"] = json!("demo:ROOT");
                    item["under"] = json!("demo:K0000");
                    json!({"op":"create", "item":item})
                })
                .collect();
            (router, json!({"ops":ops}), 2)
        }
        Case::Oversight | Case::OversightRelease => (
            fixture::oversight(&raw, &store, &router)?,
            json!({"batch_ref":"fixture", "ops":[{
                "op":"priority", "key":"demo:K0002", "priority":5,
                "reason":"Fixture priority", "finding":"fixture-1"
            }]}),
            1,
        ),
        _ => (
            router,
            json!({"ops":[{"op":"priority", "key":"demo:K0002", "priority":5}]}),
            1,
        ),
    };

    let released = matches!(case, Case::OversightRelease);
    if released {
        release_before_oversight_gate(&store, &raw, &path)?;
    }
    store.setattr("conn", &writer.connection)?;
    let body = fixture::payload(py, body)?;
    let result = timed_request(&handler, &lock, body, principal);
    if matches!(case, Case::UnsupportedKey) {
        let refused = result.unwrap_err();
        assert_eq!(
            refused.value(py).getattr("msg")?.extract::<String>()?,
            "idempotency key is unsupported for this write verb"
        );
    } else {
        if released {
            let denied = raw
                .call_method1(
                    "execute",
                    ("SELECT count(*) FROM oversight_ops WHERE outcome='denied'",),
                )?
                .call_method0("fetchone")?
                .get_item(0)?
                .extract::<usize>()?;
            assert_eq!(
                denied, 0,
                "the stale refusal used the denied budget: {result:?}"
            );
        }
        assert_eq!(
            result?
                .get_item(0)?
                .get_item("applied")?
                .extract::<usize>()?,
            expected
        );
    }
    let written = writer.observed.lock().unwrap().counts;
    let read = reader.observed.lock().unwrap().counts;
    assert_eq!(
        (
            written.items,
            written.edges,
            written.locked_items,
            written.locked_edges
        ),
        if released { (1, 1, 1, 1) } else { (0, 0, 0, 0) },
        "{written:?}"
    );
    let expected = usize::from(!matches!(case, Case::UnsupportedKey));
    assert_eq!(opens.load(Ordering::Relaxed), expected);
    assert_eq!(
        (read.items, read.edges, read.locked_items, read.locked_edges),
        (expected, expected, 0, 0),
        "{read:?}"
    );
    raw.call_method0("close")?;
    read_conn.call_method0("close")?;
    Ok(())
}

/// Use a second connection to commit a release after the request loaded its graph.
fn release_before_oversight_gate(
    store: &Bound<'_, PyAny>,
    raw: &Bound<'_, PyAny>,
    path: &std::path::Path,
) -> PyResult<()> {
    let py = store.py();
    raw.call_method1(
        "execute",
        ("UPDATE items SET state='claimed' WHERE key='demo:K0002'",),
    )?;
    let foreign = Mutex::new(Some(fixture::connect_sqlite(py, path)?.unbind()));
    let budget = store.getattr("_oversight_budget")?.unbind();
    let release = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let pending = foreign.lock().unwrap().take();
        if let Some(connection) = pending {
            let connection = connection.bind(args.py());
            connection.call_method1(
                "execute",
                ("UPDATE items SET state='open' WHERE key='demo:K0002'",),
            )?;
            connection.call_method0("close")?;
        }
        budget.bind(args.py()).call(args, kwargs).map(Bound::unbind)
    })?;
    store.setattr("_oversight_budget", release)
}

/// Build the real handler without starting a socket server for the fixture.
pub(super) fn make_handler<'py>(
    store: &Bound<'py, PyAny>,
    lock: &Bound<'py, PyAny>,
    schema: &Bound<'py, PyAny>,
    read_store: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = store.py();
    let handler_type = py
        .import("plangraph.keeper.api")?
        .getattr("KeeperHandler")?;
    let handler = py
        .import("builtins")?
        .getattr("object")?
        .call_method1("__new__", (handler_type,))?;
    let server = py.import("types")?.call_method0("SimpleNamespace")?;
    server.setattr("store", store)?;
    server.setattr("lock", lock)?;
    server.setattr("read_schema", schema)?;
    server.setattr("read_store", read_store)?;
    handler.setattr("server", server)?;

    handler.setattr("headers", PyDict::new(py))?;
    Ok(handler)
}

/// Enter the same timing context that owns the real HTTP request lock.
pub(super) fn timed_request<'py>(
    handler: &Bound<'py, PyAny>,
    lock: &Bound<'py, PyAny>,
    body: Bound<'py, PyAny>,
    principal: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = handler.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("verb", "apply_ops")?;
    let timer = py.import("plangraph.keeper.timing")?.call_method(
        "RequestTimer",
        (lock, "write"),
        Some(&kwargs),
    )?;
    super::super::request::in_context(&timer, |_| {
        handler.call_method1("_request_write", ("apply_ops", body, principal, ""))
    })
}

/// Verify the committed-read hook and timing on a real PostgreSQL adapter when configured.
#[test]
fn postgres_reads_committed_items_outside_the_http_lock() {
    let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
        eprintln!("SKIP keeper batch fixture: no authorized Postgres test DSN");
        return;
    };
    let Some(py) = interpreter_with(
        module_path!(),
        "postgres_reads_committed_items_outside_the_http_lock",
        |child| {
            child.env("PG_DSN", dsn).env_remove("PG_SCHEMA");
        },
    ) else {
        return;
    };
    install(&py).unwrap();
    Python::attach(postgres_request).unwrap();
}

/// Use a PostgreSQL read-only transaction and the native hook on the unwrapped writer.
fn postgres_request(py: Python<'_>) -> PyResult<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("keeper.db");
    let db = py.import("plangraph.keeper.db")?;
    let create = PyDict::new(py);
    create.set_item("create", true)?;
    let raw = db.call_method("open_db", (&path,), Some(&create))?;
    let schema = raw.getattr("schema")?;
    let router = fixture::router(&raw)?;
    fixture::seed(&raw, 12, 2)?;
    let lock = py.import("threading")?.call_method0("RLock")?;
    let store = fixture::store(&raw)?;
    let observed = Arc::new(Mutex::new(None));
    let measurement = Arc::clone(&observed);
    let unlocked = lock.clone().unbind();
    let read_db = db.unbind();
    let read_schema = schema.clone().unbind();
    let read_store = PyCFunction::new_closure(py, None, None, move |args, _| {
        let py = args.py();
        assert!(!unlocked.bind(py).call_method0("_is_owned")?.is_truthy()?);
        let options = PyDict::new(py);
        options.set_item("schema", read_schema.bind(py))?;
        let scope = read_db
            .bind(py)
            .call_method("read_transaction", (&path,), Some(&options))?;
        let manager = py.import("unittest.mock")?.call_method0("MagicMock")?;
        manager
            .getattr("__exit__")?
            .setattr("side_effect", scope.getattr("__exit__")?)?;
        let enter = scope.getattr("__enter__")?.unbind();
        let measurement = Arc::clone(&measurement);
        let open = PyCFunction::new_closure(py, None, None, move |args, _| {
            let conn = enter.bind(args.py()).call0()?;
            let counted = fixture::Counted::new(&conn, None)?;
            *measurement.lock().unwrap() = Some(counted.observed);
            fixture::store(&counted.connection).map(Bound::unbind)
        })?;
        manager.getattr("__enter__")?.setattr("side_effect", open)?;
        Ok::<_, PyErr>(manager.unbind())
    })?;
    let handler = make_handler(&store, &lock, &schema, read_store.as_any())?;
    let body = fixture::payload(
        py,
        json!({"ops":[super::behavior::cancel(), super::behavior::edit()]}),
    )?;
    let output = py.import("io")?.call_method0("StringIO")?;
    let stderr = py
        .import("contextlib")?
        .call_method1("redirect_stderr", (&output,))?;
    let reply = super::super::request::in_context(&stderr, |_| {
        timed_request(&handler, &lock, body, router)
    })?;
    let read = observed.lock().unwrap().take().expect("committed read");
    assert_eq!(read.lock().unwrap().counts.items, 1);
    assert_eq!(
        reply
            .get_item(0)?
            .get_item("results")?
            .get_item(1)?
            .get_item("warnings")?
            .get_item(0)?
            .extract::<String>()?,
        "dropped cancelled dependency demo:K0004",
    );
    let timing = output.call_method0("getvalue")?.extract::<String>()?;
    assert!(timing.contains("changes=2 whole_item_reads=1"), "{timing}");
    raw.call_method0("close")?;
    Ok(())
}
