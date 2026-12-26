use super::fixture::Fixture;
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use serde_json::{json, Value};

/// Inspect the committed edit made by the original apply-ops transaction.
fn event(fixture: &Fixture<'_>) -> Value {
    let payload = fixture.text_of("SELECT payload FROM events WHERE type='item_defined' AND key='demo:GOAL' ORDER BY seq DESC LIMIT 1");
    serde_json::from_str(&payload).unwrap()
}

/// Standalone dependency edits keep the router actor and a single decision reference.
#[test]
fn dep_audit_router_remove_dep_records_decision_id() {
    let Some(py) = interpreter_for(
        module_path!(),
        "dep_audit_router_remove_dep_records_decision_id",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    start_daemon_without_serving(&py);
    fixture.call("create_items", "router", &[json!([
        {"project":"demo","id":"OTHER-GOAL","kind":"goal","title":"Another route","depends_on":["LAMPS"]}
    ])]).unwrap();
    let remove = json!([{"op":"remove_dep","key":"demo:GOAL","dep":"demo:LAMPS"}]);
    let add = json!([{"op":"add_dep","key":"demo:GOAL","dep":"demo:LAMPS"}]);
    let edit_count = || {
        fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events WHERE type='item_defined' AND key='demo:GOAL'")
    };
    let before = edit_count();
    let denied = fixture
        .call("apply_ops", "lead", &[remove.clone(), json!("D-123")])
        .unwrap_err();
    assert!(denied.starts_with("forbidden:"), "{denied}");
    let cycle = fixture
        .call(
            "apply_ops",
            "router",
            &[
                json!([{"op":"add_dep","key":"demo:LAMPS","dep":"demo:GOAL"}]),
                json!("D-124"),
            ],
        )
        .unwrap_err();
    assert!(cycle.contains("cycle"), "{cycle}");
    fixture
        .call(
            "apply_ops",
            "router",
            &[remove.clone(), json!("D-123"), Value::Null, json!(true)],
        )
        .unwrap();
    assert_eq!(edit_count(), before);
    fixture
        .call("apply_ops", "router", &[remove.clone(), json!("D-123")])
        .unwrap();
    assert_eq!(event(&fixture)["decision_id"], "D-123");
    assert_eq!(fixture.text_of("SELECT actor FROM events WHERE type='item_defined' AND key='demo:GOAL' ORDER BY seq DESC LIMIT 1"), "router");
    let after = edit_count();
    fixture
        .call("apply_ops", "router", &[remove, json!("D-125")])
        .unwrap();
    assert_eq!(edit_count(), after);
    fixture
        .call(
            "apply_ops",
            "router",
            &[add.clone(), json!("notes/D-123.yml")],
        )
        .unwrap();
    assert!(event(&fixture).get("decision_id").is_none());
    fixture
        .call(
            "apply_ops",
            "router",
            &[
                json!([
                    {"op":"remove_dep","key":"demo:GOAL","dep":"demo:LAMPS"},
                    {"op":"add_dep","key":"demo:OTHER-GOAL","dep":"demo:GOAL"}
                ]),
                json!("D-126"),
            ],
        )
        .unwrap();
    assert!(event(&fixture).get("decision_id").is_none());
    fixture
        .call("apply_ops", "router", &[add, json!("D-127")])
        .unwrap();
    assert_eq!(event(&fixture)["decision_id"], "D-127");
    fixture
        .call(
            "edit_definition",
            "router",
            &[json!("demo:GOAL"), json!({"depends_on":[]})],
        )
        .unwrap();
    assert!(event(&fixture).get("decision_id").is_none());
    fixture
        .call(
            "edit_definition",
            "router",
            &[json!("demo:GOAL"), json!({"title":"Revised"})],
        )
        .unwrap();
    assert!(event(&fixture).get("decision_id").is_none());
}
