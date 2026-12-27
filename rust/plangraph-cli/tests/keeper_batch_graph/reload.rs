//! Check changes committed between loading the graph and beginning the write.
use super::{fixture, http};
use pyo3::{prelude::*, types::PyCFunction};
use regex::Regex;
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};

const RECONCILED: [&str; 6] = [
    "demo:K0002",
    "demo:K0003",
    "demo:K0004",
    "demo:K0005",
    "demo:K0006",
    "demo:NEW",
];
const DELETED: &str = "demo:K0005";
const EDITED: &str = "demo:K0002";

/// A second writer may change the graph without appending an event.
pub(super) fn exercise(py: Python<'_>) -> PyResult<()> {
    let database = fixture::Database::new(py)?;
    let raw = &database.conn;
    let foreign = database.connect()?;
    let router = fixture::router(raw)?;
    fixture::seed(raw, 12, 2)?;
    let counted = fixture::Counted::observe(raw, None, true)?;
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

    let reconciliation = Arc::clone(&counted.observed);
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
        assert_point_reads(&reconciliation.lock().unwrap().statements, &[]);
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
    let observed = counted.observed.lock().unwrap();
    // The edit refreshes K0002 after the guarded touch and again after the edge deletion.
    assert_point_reads(&observed.statements, &[EDITED, EDITED]);
    let counts = observed.counts;
    // The committed reader supplied the only full graph read.
    assert_eq!((counts.items, counts.edges), (0, 0));
    Ok(())
}

/// Compare real writer point reads, including queries that bypass Store lookup hooks.
fn assert_point_reads(statements: &[fixture::Statement], edits: &[&str]) {
    static POINT_READ: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?isx) ^\s*SELECT\b .*? \bFROM\s+ (?:[\w"]+\s*\.\s*)? "?
            (items|edges) "? \s+ .*? \bWHERE\s+ (?:[\w"]+\s*\.\s*)? "?(key|src)"?\s*="#,
        )
        .unwrap()
    });
    let mut items = Vec::new();
    let mut edges = Vec::new();
    for statement in statements {
        if let Some(fields) = POINT_READ.captures(&statement.sql) {
            let reads = if fields[1].eq_ignore_ascii_case("items") {
                &mut items
            } else {
                &mut edges
            };
            reads.push(statement.text_parameter.as_deref());
        }
    }
    let mut expected_items = RECONCILED
        .into_iter()
        .chain(edits.iter().copied())
        .map(Some)
        .collect::<Vec<_>>();
    let mut expected_edges = expected_items
        .iter()
        .copied()
        .filter(|key| *key != Some(DELETED))
        .collect::<Vec<_>>();
    for reads in [
        &mut items,
        &mut edges,
        &mut expected_items,
        &mut expected_edges,
    ] {
        reads.sort_unstable();
    }
    assert_eq!(items, expected_items, "writer item point reads");
    assert_eq!(edges, expected_edges, "writer outgoing-edge point reads");
}

/// Observe direct SQL on the real PostgreSQL adapter with a socket-free driver.
pub(crate) fn counts_direct_writer_point_reads() {
    super::with_python(|py| check_direct_writer_point_reads(py).unwrap());
}

/// Send the expected reconciliation reads through the same boundary as a direct writer query.
fn check_direct_writer_point_reads(py: Python<'_>) -> PyResult<()> {
    fixture::Counted::install(py)?;
    let raw = py.import("unittest.mock")?.call_method0("MagicMock")?;
    let cursor = raw
        .getattr("cursor")?
        .getattr("return_value")?
        .getattr("__enter__")?
        .getattr("return_value")?;
    cursor.setattr("description", py.None())?;
    cursor.setattr("rowcount", 0)?;
    let writer = py
        .import("plangraph.keeper.db_pg")?
        .call_method1("PgConnection", (&raw, "k_fixture"))?;
    let counted = fixture::Counted::observe(&writer, None, true)?;
    for key in RECONCILED {
        writer.call_method1("execute", ("SELECT * FROM items WHERE key=?", (key,)))?;
        if key != DELETED {
            writer.call_method1("execute", ("SELECT dst FROM edges WHERE src=?", (key,)))?;
        }
    }
    assert_point_reads(&counted.observed.lock().unwrap().statements, &[]);
    Ok(())
}
