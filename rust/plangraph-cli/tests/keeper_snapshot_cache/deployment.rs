//! Deployment rows in cached snapshots: freshness, parity with the fresh reader, old schema.
use super::fixture::{run, Fixture};
use plangraph_cli::keeper_deployment_schema::INSTALL;
use serde_json::{json, Value};

case!(
    /// A Keeper whose program arrived before its migration serves and caches as before.
    keeper_snapshot_cache_serves_the_old_schema,
    |f| {
        finished_task(f);
        let first = same_as_fresh(f);
        assert_eq!(task(&first)["effective_state"], "done");
        assert_eq!(task(&first)["deployment"]["disposition"], "unknown");
        assert_eq!(first["effective_counts"]["done"], 1);
    }
);

case!(
    /// Deployment rows change the next snapshot although no event records the change.
    keeper_snapshot_cache_follows_deployment_rows,
    |f| {
        finished_task(f);
        let old = same_as_fresh(f);
        assert_eq!(task(&old)["deployment"]["reason"], Value::Null);

        f.sql(INSTALL);
        let migrated = same_as_fresh(f);
        assert_eq!(task(&migrated)["deployment"]["reason"], "historical");

        f.sql("UPDATE keeper_deployment SET disposition='deployed' WHERE key='demo:TASK'");
        let deployed = same_as_fresh(f);
        assert_eq!(task(&deployed)["effective_state"], "deployed");
        assert_eq!(deployed["effective_counts"]["deployed"], 1);

        f.sql("INSERT INTO keeper_deployed_edges VALUES ('demo:GOAL','demo:TASK')");
        let required = same_as_fresh(f);
        assert_eq!(
            row(&required, "demo:GOAL")["depends_on_deployed"],
            json!(["demo:TASK"])
        );

        f.sql("DELETE FROM keeper_deployed_edges");
        let released = same_as_fresh(f);
        assert_eq!(
            row(&released, "demo:GOAL")["depends_on_deployed"],
            json!([])
        );

        f.sql("DELETE FROM keeper_deployment");
        let removed = same_as_fresh(f);
        assert_eq!(removed["effective_counts"]["deployed"], 0);
        for later in [&migrated, &deployed, &required, &released, &removed] {
            assert_eq!(later["head_seq"], old["head_seq"], "no event was written");
        }
    }
);

/// Start with one done task under an open goal, without any deployment table.
fn finished_task(f: &mut Fixture) {
    f.start(30.0);
    f.seed(false);
    f.sql("UPDATE items SET state='done' WHERE key='demo:TASK'");
}

/// Compare every view byte for byte with the uncached reader and require a cache hit.
fn same_as_fresh(f: &Fixture) -> Value {
    let full = f.get("snapshot", "reader");
    assert_eq!(full.status, 200);
    let captures = f.probes.captures.count();
    assert_eq!(f.get("snapshot", "reader").body, full.body);
    assert_eq!(
        f.probes.captures.count(),
        captures,
        "unchanged rows must hit"
    );
    let new = "effective_state,deployment,depends_on_deployed";
    let mixed = "title,project,merged_on_default,effective_state";
    let since = "2099-01-01T00:00:00Z";
    for (query, filters) in [
        ("snapshot".to_owned(), json!({})),
        ("snapshot?open=1".into(), json!({"open":1})),
        ("snapshot?closed=1".into(), json!({"closed":1})),
        (format!("snapshot?fields={new}"), json!({ "fields": new })),
        (
            format!("snapshot?closed=1&fields={mixed}"),
            json!({"closed":1,"fields":mixed}),
        ),
        (
            "snapshot?open=1&blocks=aliases,progress".into(),
            json!({"open":1,"blocks":"aliases,progress"}),
        ),
        (format!("snapshot?since={since}"), json!({ "since": since })),
    ] {
        let cached = f.get(&query, "reader");
        assert_eq!(cached.status, 200, "{query}");
        assert_eq!(
            String::from_utf8(cached.body).unwrap(),
            String::from_utf8(f.uncached("snapshot", filters)).unwrap(),
            "{query}"
        );
    }
    full.json()
}

/// Select one snapshot item.
fn row<'a>(snapshot: &'a Value, key: &str) -> &'a Value {
    snapshot["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["key"] == key)
        .unwrap()
}

/// Select the task whose deployment the cases change.
fn task(snapshot: &Value) -> &Value {
    row(snapshot, "demo:TASK")
}
