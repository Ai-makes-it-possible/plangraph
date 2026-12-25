//! A blocker's inherited priority, from the Keeper's `ready` rows into the feeder's pick.
use super::fixture::Fixture;
use crate::feeder::{pick, Policy};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use serde_json::{json, Value};

fn lane(id: &str, priority: i64, depends_on: &[&str]) -> Value {
    json!({"project":"demo", "id":id, "under":"GOAL", "title":format!("title {id}"), "priority":priority,
        "depends_on":depends_on, "done_criteria":"criteria", "description":"Why: x.\nHow: y."})
}

/// The `ready` reply as the HTTP handler builds it for the feeder.
fn ready(fixture: &Fixture) -> Value {
    let args = [json!("demo"), json!(50), Value::Null, json!(true)];
    fixture.call("ready_data", "router", &args).unwrap()
}

fn row<'a>(ready: &'a Value, key: &str) -> &'a Value {
    let rows = ready["items"].as_array().unwrap();
    rows.iter().find(|row| row["key"] == key).unwrap()
}

#[test]
fn the_feeder_picks_a_blocker_by_what_it_blocks_until_that_closes() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_feeder_picks_a_blocker_by_what_it_blocks_until_that_closes",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let items = json!([
        lane("LOW", 8, &[]),
        lane("OTHER", 9, &[]),
        lane("TOP", 10, &["demo:LOW"]),
    ]);
    fixture.call("create_items", "router", &[items]).unwrap();

    let before = ready(&fixture);
    let low = row(&before, "demo:LOW");
    assert_eq!(low["priority"], 8, "{low}");
    assert_eq!(low["effective_priority"], 10, "{low}");
    assert_eq!(low["priority_via"], "demo:TOP", "{low}");
    assert_eq!(before["items"][0]["key"], "demo:LOW", "{before}");
    let picked = pick(&before, &[], &Policy::default()).unwrap();
    assert_eq!(picked.key, "demo:LOW");
    assert_eq!(picked.fields["priority_via"], "demo:TOP");

    let loop_back = [json!("demo:LOW"), json!({"depends_on":["demo:TOP"]})];
    let refused = fixture
        .call("edit_definition", "router", &loop_back)
        .unwrap_err();
    assert!(refused.starts_with("cycle:"), "{refused}");

    let close = [json!("demo:TOP"), json!("fixture")];
    fixture.call("cancel", "router", &close).unwrap();
    let after = ready(&fixture);
    let low = row(&after, "demo:LOW");
    assert_eq!(low["effective_priority"].as_i64().unwrap_or(8), 8, "{low}");
    assert!(low["priority_via"].is_null(), "{low}");
    assert_eq!(
        pick(&after, &[], &Policy::default()).unwrap().key,
        "demo:OTHER"
    );
}
