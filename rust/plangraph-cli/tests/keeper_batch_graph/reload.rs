//! Check changes committed between loading the graph and beginning the write.
use super::{fixture, http};
use pyo3::{prelude::*, types::PyCFunction};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// A second writer may change the graph without appending an event.
pub(super) fn exercise(py: Python<'_>) -> PyResult<()> {
    let database = fixture::Database::new(py)?;
    let raw = &database.conn;
    let foreign = database.connect()?;
    let router = fixture::router(raw)?;
    fixture::seed(raw, 12, 2)?;
    let counted = fixture::Counted::observe(raw, None, false)?;
    let store = fixture::store(raw)?;

    let foreign = foreign.unbind();
    let prelock = store.getattr("_prelock")?.unbind();
    let race = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        let result = prelock.bind(py).call(args, kwargs)?;
        let foreign = foreign.bind(py);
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
        Ok::<_, PyErr>(result.unbind())
    })?;
    store.setattr("_prelock", race)?;

    let refreshed = Arc::new(Mutex::new(Vec::new()));
    let selected = Arc::clone(&refreshed);
    let db_item = store.getattr("_native_batch_db_item")?.unbind();
    let item = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        selected
            .lock()
            .unwrap()
            .push(args.get_item(0)?.extract::<String>()?);
        db_item
            .bind(args.py())
            .call(args, kwargs)
            .map(Bound::unbind)
    })?;
    store.setattr("_native_batch_db_item", item)?;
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
        let mut looked_up = refreshed.lock().unwrap().clone();
        looked_up.sort_unstable();
        assert_eq!(
            looked_up,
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
    let answer = http::apply(
        &database,
        &store,
        router,
        serde_json::json!({"ops":ops, "dry_run":true}),
    )?;
    let warning = answer
        .get_item("results")?
        .get_item(0)?
        .get_item("warnings")?
        .get_item(0)?
        .extract::<String>()?;
    assert_eq!(warning, "dropped cancelled dependency demo:K0004");
    let counts = counted.observed.lock().unwrap().counts;
    // The committed reader supplied the only full graph read.
    assert_eq!((counts.items, counts.edges), (0, 0));
    Ok(())
}
