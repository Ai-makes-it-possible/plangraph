//! Check changes committed between loading the graph and beginning the write.
use super::fixture;
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// A second writer may change the graph without appending an event.
pub(super) fn exercise(py: Python<'_>) -> PyResult<()> {
    let database = fixture::Database::new(py)?;
    let raw = database.conn.clone();
    let foreign = database.connect()?;
    let router = fixture::router(&raw)?;
    fixture::seed(&raw, 12, 2)?;
    let counted = fixture::Counted::new(&raw, None)?;
    let store = fixture::store(&counted.connection)?;

    let foreign = foreign.unbind();
    let execute = counted.connection.getattr("_batch_test_observe")?.unbind();
    let refreshed = Arc::new(Mutex::new(Vec::new()));
    let selected = Arc::clone(&refreshed);
    let race = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let statement = args.get_item(1)?.extract::<String>()?;
        if statement == "BEGIN IMMEDIATE" {
            let foreign = foreign.bind(args.py());
            for sql in [
                "BEGIN IMMEDIATE",
                "UPDATE items SET state='cancelled' WHERE key='demo:K0004'",
                "INSERT INTO items (key,project,id) VALUES ('demo:NEW','demo','NEW')",
                "DELETE FROM items WHERE key='demo:K0005'",
                "DELETE FROM edges WHERE src IN ('demo:K0003','demo:K0005')",
                "UPDATE edges SET dst='demo:K0003' WHERE src='demo:K0002'",
                "INSERT INTO edges(src,dst) VALUES ('demo:K0006','demo:K0001')",
                "INSERT INTO edges(src,dst) VALUES ('demo:NEW','demo:ROOT')",
                "COMMIT",
            ] {
                foreign.call_method1("execute", (sql,))?;
            }
            foreign.call_method0("close")?;
        }
        if statement == "SELECT * FROM items WHERE key=?" {
            let key = args.get_item(2)?.get_item(0)?.extract::<String>()?;
            selected.lock().unwrap().push(key);
        }
        execute
            .bind(args.py())
            .call(args, kwargs)
            .map(Bound::unbind)
    })?;
    counted.connection.setattr("_batch_test_observe", race)?;
    let guarded = store.getattr("_guarded_op")?.unbind();
    let graph = store.getattr("_all_items")?.unbind();
    let inspect = PyCFunction::new_closure(py, None, None, move |args, _| {
        let rows = graph.bind(args.py()).call0()?;
        let mut deps = BTreeMap::new();
        for row in rows.try_iter()? {
            let row = row?;
            let key = row.get_item("key")?.extract::<String>()?;
            let links = row.get_item("depends_on")?.extract::<Vec<String>>()?;
            deps.insert(key, links);
        }
        assert_eq!(deps["demo:K0002"], ["demo:K0003"]);
        assert!(deps["demo:K0003"].is_empty());
        assert_eq!(deps["demo:K0006"], ["demo:K0001"]);
        assert_eq!(deps["demo:NEW"], ["demo:ROOT"]);
        assert!(!deps.contains_key("demo:K0005"));
        assert_eq!(
            *refreshed.lock().unwrap(),
            [
                "demo:K0002",
                "demo:K0003",
                "demo:K0004",
                "demo:K0005",
                "demo:K0006",
                "demo:NEW"
            ]
        );
        guarded.bind(args.py()).call1(args).map(Bound::unbind)
    })?;
    store.setattr("_guarded_op", inspect)?;
    let ops = serde_json::json!([{
        "op": "edit",
        "key": "demo:K0002",
        "fields": {"depends_on": ["demo:K0004"]}
    }]);
    let ops = py
        .import("json")?
        .call_method1("loads", (ops.to_string(),))?;
    let options = PyDict::new(py);
    options.set_item("dry_run", true)?;
    let answer = store.call_method("apply_ops", (router, ops), Some(&options))?;
    let warning = answer
        .get_item("results")?
        .get_item(0)?
        .get_item("warnings")?
        .get_item(0)?
        .extract::<String>()?;
    assert_eq!(warning, "dropped cancelled dependency demo:K0004");
    let counts = counted.observed.lock().unwrap().counts;
    assert_eq!(counts.items, 1);
    assert_eq!(counts.edges, 1);
    Ok(())
}
