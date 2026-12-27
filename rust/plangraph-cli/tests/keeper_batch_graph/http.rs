//! Count whole graph reads across the HTTP lock, including the first daemon batch.
use super::{fixture, install, postgres, reader::Reader};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::{json, Value};
use std::sync::Mutex;

#[derive(Clone, Copy)]
enum Case {
    Slice,
    Oversight,
    OversightRelease,
    UnsupportedKey,
    Startup,
}

#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
/// A slice parent lineage query must leave the graph available for the next op.
fn slice_creates_keep_the_prefetched_graph() {
    check("slice_creates_keep_the_prefetched_graph", Case::Slice);
}

#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
/// Neither oversight gate should fetch the graph under the HTTP lock.
fn cold_oversight_uses_the_prefetch_before_and_after_begin() {
    check(
        "cold_oversight_uses_the_prefetch_before_and_after_begin",
        Case::Oversight,
    );
}

#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
/// A release after prefetch must prevent a stale refusal from using the denied budget.
fn oversight_rechecks_a_prefetched_refusal_after_release() {
    check(
        "oversight_rechecks_a_prefetched_refusal_after_release",
        Case::OversightRelease,
    );
}

#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
/// The original header refusal still applies and opens no graph reader.
fn unsupported_idempotency_key_does_no_graph_io() {
    check(
        "unsupported_idempotency_key_does_no_graph_io",
        Case::UnsupportedKey,
    );
}

#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
/// A request can arrive before the daemon invokes its ready callback.
fn first_daemon_batch_has_hooks_before_ready() {
    check("first_daemon_batch_has_hooks_before_ready", Case::Startup);
}

/// Isolate hooks and verify the production binding order at the daemon entry.
fn check(name: &str, case: Case) {
    postgres(module_path!(), name, |py| {
        if matches!(case, Case::Startup) {
            check_startup(py).unwrap();
        } else {
            install(py, false).unwrap();
            request(py, case).unwrap();
        }
    });
}

/// Execute a request as soon as the Python daemon entry is called, before ready.
fn check_startup(py: Python<'_>) -> PyResult<()> {
    fixture::Counted::install(py)?;
    let daemon = py.import("plangraph.keeper.daemon")?;
    let run = PyCFunction::new_closure(py, None, None, |args, _| -> PyResult<i32> {
        request(args.py(), Case::Startup)?;
        Ok(0)
    })?;
    daemon.setattr("run", run)?;
    let config = py.import("types")?.call_method0("SimpleNamespace")?;
    config.setattr("_data", PyDict::new(py))?;
    assert_eq!(
        plangraph_cli::keeper_policy::run_embedded_keeper_daemon(&config, PyDict::new(py).as_any()),
        Ok(0)
    );
    Ok(())
}

/// Drive the real handler and Store with a cold cache and count SQL on both connections.
fn request(py: Python<'_>, case: Case) -> PyResult<()> {
    let database = fixture::Database::new(py)?;
    let raw = &database.conn;
    let router = fixture::router(raw)?;
    fixture::seed(raw, 12, 2)?;
    let lock = py.import("threading")?.call_method0("RLock")?;
    let writer = fixture::Counted::observe(raw, Some(&lock), false)?;
    let store = fixture::store(raw)?;
    let reader = Reader::new(&database, &lock)?;
    let handler = make_handler(&store, &lock, &database.schema, reader.open.as_any())?;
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
            fixture::oversight(raw, &store, &router)?,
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
        release_before_oversight_gate(&store, &database)?;
    }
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
    reader.verify_opens(expected);
    reader.verify(expected, |_| {});
    Ok(())
}

/// Use a second connection to commit a release after the request loaded its graph.
fn release_before_oversight_gate(
    store: &Bound<'_, PyAny>,
    database: &fixture::Database<'_>,
) -> PyResult<()> {
    let py = store.py();
    database.conn.call_method1(
        "execute",
        ("UPDATE items SET state='claimed' WHERE key='demo:K0002'",),
    )?;
    let foreign = Mutex::new(Some(database.connect()?.unbind()));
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

/// Exercise the request with an isolated committed snapshot before the writer transaction.
pub(super) fn apply<'py>(
    database: &fixture::Database<'py>,
    store: &Bound<'py, PyAny>,
    principal: Bound<'py, PyAny>,
    body: Value,
) -> PyResult<Bound<'py, PyAny>> {
    let py = store.py();
    let lock = py.import("threading")?.call_method0("RLock")?;
    let reader = Reader::new(database, &lock)?;
    let handler = make_handler(store, &lock, &database.schema, reader.open.as_any())?;
    let reply = timed_request(&handler, &lock, fixture::payload(py, body)?, principal)?;
    reader.verify(1, |_| {});
    reply.get_item(0)
}

/// Enter the same timing context that owns the real HTTP request lock.
pub(super) fn timed_request<'py>(
    handler: &Bound<'py, PyAny>,
    lock: &Bound<'py, PyAny>,
    body: Bound<'py, PyAny>,
    principal: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    timed_request_with_timer(handler, lock, body, principal).map(|(reply, _)| reply)
}

/// Return the timer so a benchmark can read the recorded lock hold.
pub(super) fn timed_request_with_timer<'py>(
    handler: &Bound<'py, PyAny>,
    lock: &Bound<'py, PyAny>,
    body: Bound<'py, PyAny>,
    principal: Bound<'py, PyAny>,
) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    let py = handler.py();
    let kwargs = PyDict::new(py);
    kwargs.set_item("verb", "apply_ops")?;
    let timer = py.import("plangraph.keeper.timing")?.call_method(
        "RequestTimer",
        (lock, "write"),
        Some(&kwargs),
    )?;
    let reply = super::in_context(&timer, || {
        handler.call_method1("_request_write", ("apply_ops", body, principal, ""))
    })?;
    Ok((reply, timer))
}

/// Verify the committed-read hook and timing on a real PostgreSQL adapter when configured.
#[test]
#[cfg_attr(not(keeper_batch_postgres), ignore = "requires a PostgreSQL fixture")]
fn reads_committed_items_outside_the_http_lock() {
    postgres(
        module_path!(),
        "reads_committed_items_outside_the_http_lock",
        |py| {
            install(py, false).unwrap();
            postgres_request(py).unwrap();
        },
    );
}

/// Use a PostgreSQL read-only transaction and the native hook on the unwrapped writer.
fn postgres_request(py: Python<'_>) -> PyResult<()> {
    let database = fixture::Database::new(py)?;
    let raw = &database.conn;
    let router = fixture::router(raw)?;
    fixture::seed(raw, 12, 2)?;
    let lock = py.import("threading")?.call_method0("RLock")?;
    let store = fixture::store(raw)?;
    let reader = Reader::new(&database, &lock)?;
    let handler = make_handler(&store, &lock, &database.schema, reader.open.as_any())?;
    let body = fixture::payload(
        py,
        json!({"ops":[super::behavior::cancel(), super::behavior::edit()]}),
    )?;
    let output = py.import("io")?.call_method0("StringIO")?;
    let stderr = py
        .import("contextlib")?
        .call_method1("redirect_stderr", (&output,))?;
    let reply = super::in_context(&stderr, || timed_request(&handler, &lock, body, router))?;
    reader.verify(1, |_| {});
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
    Ok(())
}
