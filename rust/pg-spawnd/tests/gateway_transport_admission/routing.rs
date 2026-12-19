use super::{binary, marker_script, TempDir};
use serde_json::{json, Value};
use std::process::Command;

/// The installed route uses current transport facts and keeps the remaining candidate order.
#[test]
fn installed_route_reports_transport_and_expiry_skips() {
    let state = TempDir::new();
    let route = state.path().join("adapter");
    let meta =
        json!({"id":"meta-leg","model":"meta/muse-ember","harness":"opencode","roles":["review"]});
    let disabled = json!({"id":"held","model":"omniroute/held","harness":"opencode","roles":["review"],"disabled":"operator hold","expires":4102444800_u64});
    let go = json!({"id":"go","model":"opencode-go/muse-ember","harness":"opencode","roles":["review"],"disabled":"old hold","expires":1});
    let router = json!({"id":"openrouter","model":"openrouter/meta-llama/model","harness":"opencode","roles":["review"]});
    marker_script(
        &route,
        "routed",
        Some(&json!({
            "first_leg":meta,"legs":[meta,disabled,go,router],
            "review_seats":[meta,go],"smart_review_candidates":["meta-leg","go"],
            "seat_coverage":[{"leg":"meta-leg"},{"leg":"go"}],
            "skipped":[{"leg":"other","reason":"limited"}]
        })),
    );
    let output = Command::new(binary::spawnd())
        .args(["route", "--card", "{}", "--role", "review", "--json"])
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_ADAPTER", &route)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["first_leg"], go);
    assert_eq!(plan["legs"], json!([go, router]));
    assert_eq!(plan["review_seats"], json!([go]));
    assert_eq!(plan["smart_review_candidates"], json!(["go"]));
    assert_eq!(plan["seat_coverage"], json!([{"leg":"go"}]));
    assert_eq!(plan["skipped"][0]["reason"], "limited");
    assert_eq!(plan["skipped"][1]["code"], "gateway_transport_disabled");
    assert_eq!(plan["skipped"][2]["evidence"]["reason"], "operator hold");
}

/// The separately rendered first row must pass the same policy as the list of legs.
#[test]
fn installed_route_refuses_a_conflicting_first_binding() {
    let state = TempDir::new();
    let route = state.path().join("adapter");
    let bound = json!({"id":"first","model":"opencode-go/muse-ember","harness":"opencode"});
    let retired = json!({"id":"first","model":"console-meta/muse-spark","harness":"opencode"});
    let backup = json!({"id":"backup","model":"openrouter/model","harness":"opencode"});
    marker_script(
        &route,
        "routed",
        Some(&json!({"first_leg":retired,"legs":[bound,backup]})),
    );
    let output = Command::new(binary::spawnd())
        .args(["route", "--card", "{}", "--json"])
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_ADAPTER", &route)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["first_leg"], backup);
    assert_eq!(plan["legs"], json!([backup]));
    assert_eq!(plan["skipped"].as_array().unwrap().len(), 1);
    assert_eq!(plan["skipped"][0]["code"], "gateway_transport_disabled");
}
