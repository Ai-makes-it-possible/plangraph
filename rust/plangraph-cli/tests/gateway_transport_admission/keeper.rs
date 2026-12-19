use serde_json::{json, Value};
use std::process::{Command, Stdio};

fn routing_policy(action: &str, input: &Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["routing-policy", action])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn phase_assembly_defers_later_overlaps_and_preserves_candidate_evidence() {
    let a = json!({"key":"fixture:A","ready":true,"route":{"legs":["writer"]},
        "start_allowed":true,"findings":[],"write_set":["src/*"]});
    let b = json!({"key":"fixture:B","ready":true,"route":{"legs":["writer"]},
        "start_allowed":true,"shadow_id":11,"write_set":["src/main.rs"]});
    let unavailable = json!({"key":"fixture:C","ready":true,"route":null,
        "start_allowed":true,"route_error":"no candidate"});
    let denied = json!({"key":"fixture:D","ready":true,"route":{"legs":["writer"]},
        "start_allowed":false,"start_reason":"at capacity"});
    let invalid = json!({"key":"fixture:E","ready":false,"route":{"legs":["writer"]},
        "start_allowed":true,"findings":[{"code":"no_check"}]});
    let overlap = json!({"a":"fixture:A","b":"fixture:B","path_a":"src/*","path_b":"src/main.rs"});
    let mut input = json!({
        "phase":"fixture:phase","review_method":{"mode":"batch"},"review_scope":"batch",
        "leg_count":1,"cards":[a,b,unavailable,denied,invalid],"overlaps":[overlap],
        "skipped":[{"key":"fixture:done","why":"already_done"}],
        "busy":[{"key":"fixture:busy","state":"running"}],
    });
    let plan = routing_policy("phase-plan", &input);
    assert_eq!(plan["overlaps"], json!([overlap]));
    assert_eq!(plan["cards"][0]["deferred"], false);
    assert_eq!(plan["cards"][1]["deferred"], true);
    assert_eq!(plan["cards"][1]["shadow_id"], 11);
    assert_eq!(plan["cards"][2]["route_error"], "no candidate");
    assert_eq!(plan["cards"][3]["start_reason"], "at capacity");
    assert_eq!(plan["cards"][4]["findings"], invalid["findings"]);
    assert_eq!(plan["skipped"], input["skipped"]);
    assert_eq!(plan["busy"], input["busy"]);
    assert_eq!(plan["ready"], true);
    assert_eq!(
        routing_policy("phase-startable", &plan),
        json!(["fixture:A"])
    );
    input["leg_count"] = json!(0);
    let blocked = routing_policy("phase-plan", &input);
    assert_eq!(blocked["ready"], false);
    assert_eq!(blocked["blocked"], json!(["no opencode leg"]));
}
