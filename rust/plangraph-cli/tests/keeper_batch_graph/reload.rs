//! Check changes committed between loading the graph and beginning the write.
use super::{
    behavior::{cancel, edit, priority, Case},
    fixture, install, postgres,
};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

const UNRELATED_COMMIT: &str =
    "INSERT INTO schema_migrations (version,name,applied_at) VALUES (2147483647,'batch fixture','')";

/// A commit from another client must not discard a complete item read.
pub(crate) fn unrelated_commit_during_the_early_read_keeps_the_graph() {
    postgres(
        module_path!(),
        "unrelated_commit_during_the_early_read_keeps_the_graph",
        |py| {
            install(py).unwrap();
            let case = Case::new(py).unwrap();
            let committed = commit_during_item_read(&case, UNRELATED_COMMIT).unwrap();
            let reply = case.apply(json!([priority()]), false).unwrap();
            assert_eq!(
                reply
                    .get_item("applied")
                    .unwrap()
                    .extract::<usize>()
                    .unwrap(),
                1
            );
            assert!(committed.load(Ordering::Relaxed));
            assert_eq!(case.counted.observed.lock().unwrap().counts.items, 1);
        },
    );
}

/// A changed item is reloaded by key after its old row was fetched.
pub(crate) fn item_commit_during_the_early_read_refreshes_the_item() {
    postgres(
        module_path!(),
        "item_commit_during_the_early_read_refreshes_the_item",
        |py| {
            install(py).unwrap();
            let case = Case::new(py).unwrap();
            let committed = commit_during_item_read(
                &case,
                "UPDATE items SET state='cancelled' WHERE key='demo:K0004'",
            )
            .unwrap();
            let reply = case.apply(json!([edit()]), true).unwrap();
            let warning: String = reply
                .get_item("results")
                .unwrap()
                .get_item(0)
                .unwrap()
                .get_item("warnings")
                .unwrap()
                .get_item(0)
                .unwrap()
                .extract()
                .unwrap();
            assert_eq!(warning, "dropped cancelled dependency demo:K0004");
            assert!(committed.load(Ordering::Relaxed));
            assert_eq!(case.counted.observed.lock().unwrap().counts.items, 1);
        },
    );
}

/// Count real validation calls below the native reuse hook.
pub(crate) fn final_validation_reuses_findings_only_for_the_verified_graph() {
    postgres(
        module_path!(),
        "final_validation_reuses_findings_only_for_the_verified_graph",
        |py| {
            check_validation_reuse(py).unwrap();
        },
    );
}

fn check_validation_reuse(py: Python<'_>) -> PyResult<()> {
    let views = py.import("plangraph.views")?;
    let validate = views.getattr("validate")?.unbind();
    let in_final = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let final_phase = Arc::clone(&in_final);
    let observed = Arc::clone(&calls);
    let count = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        observed
            .lock()
            .unwrap()
            .push(final_phase.load(Ordering::Relaxed));
        validate
            .bind(args.py())
            .call(args, kwargs)
            .map(Bound::unbind)
    })?;
    views.setattr("validate", count)?;
    install(py)?;

    for (foreign_sql, op, expected) in [
        (None, priority(), &[false][..]),
        (Some(UNRELATED_COMMIT), priority(), &[false][..]),
        (None, cancel(), &[false, true][..]),
        (
            Some("UPDATE items SET title='Changed by another writer' WHERE key='demo:K0004'"),
            priority(),
            &[false, true, true][..],
        ),
        (
            Some("DELETE FROM edges WHERE src='demo:K0002' AND dst='demo:K0004'"),
            priority(),
            &[false, true, true][..],
        ),
    ] {
        let case = Case::new(py)?;
        let committed = foreign_sql
            .map(|sql| commit_during_item_read(&case, sql))
            .transpose()?;
        let final_validation = case.store.getattr("_final_validation")?.unbind();
        let final_phase = Arc::clone(&in_final);
        let final_check = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            final_phase.store(true, Ordering::Relaxed);
            let result = final_validation.bind(args.py()).call(args, kwargs);
            final_phase.store(false, Ordering::Relaxed);
            result.map(Bound::unbind)
        })?;
        case.store.setattr("_final_validation", final_check)?;
        calls.lock().unwrap().clear();
        let reply = case.apply(json!([op]), false)?;
        assert_eq!(reply.get_item("applied")?.extract::<usize>()?, 1);
        assert!(committed.is_none_or(|fired| fired.load(Ordering::Relaxed)));
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            expected,
            "validator calls outside and during the final check after {foreign_sql:?}"
        );
        assert_eq!(case.counted.observed.lock().unwrap().counts.items, 1);
    }
    Ok(())
}

/// Commit on the other connection after PostgreSQL buffered the early item rows.
pub(super) fn commit_during_item_read(
    case: &Case<'_>,
    sql: &'static str,
) -> PyResult<Arc<AtomicBool>> {
    let foreign = Mutex::new(Some(case.connect()?.unbind()));
    let committed = Arc::new(AtomicBool::new(false));
    let fired = Arc::clone(&committed);
    let execute = case.raw.getattr("_batch_test_observe")?.unbind();
    let race = PyCFunction::new_closure(case.raw.py(), None, None, move |args, kwargs| {
        let py = args.py();
        let result = execute.bind(py).call(args, kwargs)?;
        let statement: String = args.get_item(1)?.extract()?;
        if fixture::statements::full_reads(&statement).0 != 0 {
            let pending = foreign.lock().unwrap().take();
            if let Some(connection) = pending {
                assert!(!args.get_item(0)?.getattr("in_transaction")?.is_truthy()?);
                let connection = connection.bind(py);
                connection.call_method1("execute", (sql,))?;
                connection.call_method0("close")?;
                fired.store(true, Ordering::Relaxed);
            }
        }
        Ok::<_, PyErr>(result.unbind())
    })?;
    case.raw.setattr("_batch_test_observe", race)?;
    Ok(committed)
}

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
