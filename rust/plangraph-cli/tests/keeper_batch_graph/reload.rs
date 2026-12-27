//! Check changes committed between loading the graph and beginning the write.
use super::{fixture, http};
use pyo3::{prelude::*, types::PyCFunction};
use std::{collections::BTreeMap, iter, sync::Arc};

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
        assert_writer_reads(&reconciliation.lock().unwrap(), 1, false);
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
    assert_writer_reads(&observed, 1, true);
    Ok(())
}

/// Compare writer graph SELECT counts by key, excluding the named reconciliation query.
fn assert_writer_reads(observed: &fixture::Observed, comparisons: usize, edited: bool) {
    let counts = observed.counts;
    assert_eq!(counts.reconciliations, comparisons);
    // The committed reader supplied the only full graph read.
    assert_eq!((counts.items, counts.edges), (0, 0));
    let mut items = Vec::new();
    let mut edges = Vec::new();
    for statement in &observed.statements {
        let reads = fixture::statements::graph_selects(&statement.sql);
        if !reads.reconciliation {
            let key = statement.text_parameter.as_deref();
            items.extend(iter::repeat_n(key, reads.tables.0));
            edges.extend(iter::repeat_n(key, reads.tables.1));
        }
    }
    // Graph::reconcile reloads each changed key and its edges, if the item still exists.
    let mut expected_items: Vec<_> = RECONCILED.into_iter().map(Some).collect();
    let mut expected_edges: Vec<_> = expected_items
        .iter()
        .copied()
        .filter(|key| *key != Some(DELETED))
        .collect();
    if edited {
        expected_items.extend([
            Some(EDITED), // The dependency recheck refreshes the item after _guarded_touch.
            Some(EDITED), // record_audience looks up recipients for the item_defined event.
            Some(EDITED), // _edit_op refreshes the item after deleting edges to report dropped deps.
        ]);
        expected_edges.extend([
            Some(EDITED), // The post-touch refresh reads outgoing edges for the dependency recheck.
            Some(EDITED), // The post-deletion refresh reads outgoing edges for dropped_deps.
        ]);
    }
    items.sort_unstable();
    expected_items.sort_unstable();
    edges.sort_unstable();
    expected_edges.sort_unstable();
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
    for (sql, key) in [
        ("SELECT * FROM items WHERE TRUE AND key=?", RECONCILED[0]),
        ("SELECT * FROM \"items\" i WHERE (? = i.key)", RECONCILED[1]),
        (
            "WITH target AS (SELECT key FROM items WHERE key IN (?)) SELECT * FROM target",
            RECONCILED[2],
        ),
        (
            "SELECT key FROM ONLY (items) WHERE key=? EXCEPT SELECT NULL",
            RECONCILED[3],
        ),
        (
            "SELECT i.* FROM (SELECT 1) p, public.items i WHERE i.key=?",
            RECONCILED[4],
        ),
        (
            "SELECT * FROM (prior p JOIN items i ON p.key=i.key) WHERE i.key=?",
            RECONCILED[5],
        ),
    ]
    .into_iter()
    .rev()
    {
        writer.call_method1("execute", (sql, (key,)))?;
        if key != DELETED {
            writer.call_method1(
                "execute",
                ("SELECT dst FROM edges WHERE TRUE AND src=?", (key,)),
            )?;
        }
    }
    assert_writer_reads(&counted.observed.lock().unwrap(), 0, false);
    Ok(())
}
