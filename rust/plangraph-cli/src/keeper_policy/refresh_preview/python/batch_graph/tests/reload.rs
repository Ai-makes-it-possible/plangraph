//! Check changes committed between loading the graph and beginning the write.
use super::{fixture, install, Interpreter};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::{
    collections::BTreeMap,
    ffi::CString,
    sync::{Arc, Mutex},
};
use tempfile::tempdir;

/// Exercise item changes, deletions and edge-only changes from a second connection.
pub(super) fn exercise(interpreter: &Interpreter, postgres: bool) {
    install(interpreter).unwrap();
    Python::attach(|py| check_foreign_commit(py, postgres)).unwrap();
}

/// A second writer may change the graph without appending an event.
fn check_foreign_commit(py: Python<'_>, postgres: bool) -> PyResult<()> {
    let temp = tempdir()?;
    let path = temp.path().join("fixture.db");
    let vars = PyDict::new(py);
    py.run(&CString::new(fixture::FIXTURE).unwrap(), Some(&vars), None)?;
    let fixture = if postgres {
        let open = vars.get_item("db")?.unwrap().getattr("open_db")?;
        let options = PyDict::new(py);
        options.set_item("create", true)?;
        let raw = open.call((&path,), Some(&options))?;
        options.clear();
        options.set_item("schema", raw.getattr("schema")?)?;
        (open.call((&path,), Some(&options))?, raw)
    } else {
        let raw = vars.get_item("open_sqlite")?.unwrap().call1((&path,))?;
        let sqlite = vars.get_item("sqlite3")?.unwrap();
        let settings = PyDict::new(py);
        settings.set_item("isolation_level", py.None())?;
        let foreign = sqlite.getattr("connect")?.call((&path,), Some(&settings))?;
        let collate = PyCFunction::new_closure(py, None, None, |args, _| -> PyResult<i32> {
            let left = args.get_item(0)?.extract::<String>()?;
            let right = args.get_item(1)?.extract::<String>()?;
            Ok(left.cmp(&right) as i32)
        })?;
        foreign.call_method1("create_collation", ("C", collate))?;
        (foreign, raw)
    };
    let (foreign, raw) = fixture;
    let auth = vars.get_item("auth")?.unwrap();
    let router_token = auth.call_method1(
        "add_principal",
        (&raw, "router", "router", Vec::<String>::new()),
    )?;
    let router = auth.call_method1("authenticate", (&raw, router_token))?;
    vars.get_item("seed")?.unwrap().call1((&raw, 12, 2))?;
    let counted = vars.get_item("Counted")?.unwrap().call1((&raw,))?;
    let store = vars.get_item("Store")?.unwrap().call1((&counted,))?;

    let foreign = foreign.unbind();
    let execute = counted.getattr("execute")?.unbind();
    let refreshed = Arc::new(Mutex::new(Vec::new()));
    let selected = Arc::clone(&refreshed);
    let race = PyCFunction::new_closure(py, None, None, move |args, _| {
        let statement = args.get_item(0)?.extract::<String>()?;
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
            let key = args.get_item(1)?.get_item(0)?.extract::<String>()?;
            selected.lock().unwrap().push(key);
        }
        execute.bind(args.py()).call1(args).map(Bound::unbind)
    })?;
    counted.setattr("execute", race)?;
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
    let counts = counted.getattr("counts")?;
    assert_eq!(counts.get_item("items")?.extract::<usize>()?, 1);
    assert_eq!(counts.get_item("edges")?.extract::<usize>()?, 1);
    raw.call_method0("close")?;
    Ok(())
}
