//! Check changes committed between loading the graph and beginning the write.
use super::{fixture, install, Interpreter};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tempfile::tempdir;

/// Exercise item changes, deletions and edge-only changes from a second connection.
pub(super) fn exercise(interpreter: &Interpreter, postgres: bool) {
    Python::attach(|py| check_foreign_commit(py, interpreter, postgres)).unwrap();
}

/// A second writer may change the graph without appending an event.
fn check_foreign_commit(py: Python<'_>, interpreter: &Interpreter, postgres: bool) -> PyResult<()> {
    let temp = tempdir()?;
    let path = temp.path().join("fixture.db");
    let (foreign, raw) = if postgres {
        let db = py.import("plangraph.keeper.db")?;
        let open = db.getattr("open_db")?;
        let options = PyDict::new(py);
        options.set_item("create", true)?;
        let raw = open.call((&path,), Some(&options))?;
        options.clear();
        options.set_item("schema", raw.getattr("schema")?)?;
        (open.call((&path,), Some(&options))?, raw)
    } else {
        let raw = fixture::open_sqlite(py, &path)?;
        (fixture::connect_sqlite(py, &path)?, raw)
    };
    let router = fixture::router(&raw)?;
    fixture::seed(&raw, 12, 2)?;
    let counted = if postgres {
        fixture::Counted::observe_postgres(interpreter, &raw, None, false)?
    } else {
        fixture::Counted::new(&raw, None)?
    };
    install(interpreter).unwrap();
    let store = fixture::store(&counted.connection)?;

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
    raw.call_method0("close")?;
    Ok(())
}
