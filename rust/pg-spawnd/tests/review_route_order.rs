//! D-7461: the review route picks the seat by the writer family of the head.
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};

const SONNET: &str = "claude-sonnet-5-5-high";
const SOL: &str = "gpt-6.2-sol-medium"; // the seat id; the model runs high

const ROUTE: &str = r#"
import json, sys
from plangraph.planner.route_policy import RoutePolicy
from plangraph.planner.routing import plan_spawn

case = json.loads(sys.argv[1])
plan = plan_spawn(dict(case['card'], estimate_tokens=1000), role='review', writer_families=tuple(case['writers']),
                  policy=RoutePolicy(), installed=lambda _: True, catalog_rows=(),
                  leg_reader=lambda key, **_: dict(state='limited' if case['only'] and case['only'] not in key else 'ok', evidence=None))
first = plan.first_leg
print(json.dumps(dict(
    first=None if first is None else dict(id=first.id, model=first.model, effort=first.effort),
    seats=[dict(id=l.id, family=l.family) for l in plan.review_seats],
    legs=[dict(id=l.id, family=l.family) for l in plan.legs],
    skipped={s['leg']: s['reason'] for s in plan.skipped}, error=plan.error)))
"#;

fn python(script: &str, argument: &str) -> Value {
    let policy = test_python::cargo_binary("plangraph").expect("build the routing policy CLI");
    let output = test_python::command()
        .env("PLANGRAPH_BIN", policy)
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .args(["-c", script, argument])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// The review route when only the leg states whose key contains `only` are usable ("" keeps all).
fn route_only(writer: &str, card: Value, only: &str) -> Value {
    let case = json!({"writers":[writer], "card":card, "only":only});
    python(ROUTE, &case.to_string())
}

fn route(writer: &str, card: Value) -> Value {
    route_only(writer, card, "")
}

fn ids(rows: &Value) -> Vec<&str> {
    let rows = rows.as_array().unwrap();
    rows.iter().map(|row| row["id"].as_str().unwrap()).collect()
}

#[test]
fn a_gpt_written_head_gets_sonnet_at_high_effort_as_its_only_seat() {
    let plan = route("gpt-6.2-sol", json!({}));
    assert_eq!(
        plan["first"],
        json!({"id":SONNET, "model":"claude-sonnet-5-6", "effort":"high"}),
        "{plan}"
    );
    assert_eq!(ids(&plan["seats"]), [SONNET]);
    assert!(plan["error"].is_null(), "{plan}");
    assert!(plan["skipped"][SONNET].is_null(), "{plan}");
}

#[test]
fn a_claude_written_head_gets_gpt_at_high_effort_as_its_only_seat() {
    let plan = route("claude-sonnet-5-6", json!({}));
    assert_eq!(
        plan["first"],
        json!({"id":SOL, "model":"gpt-6.2-sol-high", "effort":"high"}),
        "{plan}"
    );
    assert_eq!(ids(&plan["seats"]), [SOL]);
    assert!(plan["error"].is_null(), "{plan}");
}

#[test]
fn a_required_pair_card_gets_two_families() {
    for writer in ["gpt-6.2-sol", "claude-sonnet-5-6"] {
        let plan = route(writer, json!({"required_review_pair":true}));
        let seats = plan["seats"].as_array().unwrap();
        assert_eq!(seats.len(), 2, "{plan}");
        assert_ne!(seats[0]["family"], seats[1]["family"]);
        assert!(plan["error"].is_null(), "{plan}");
    }
}

#[test]
fn a_high_risk_card_keeps_one_seat_outside_the_anthropic_family() {
    let plan = route("gpt-6.2-sol", json!({"risk":"high"}));
    let seats = plan["seats"].as_array().unwrap();
    assert_eq!(seats.len(), 1, "{plan}");
    assert!(
        !["claude", "gpt"].contains(&seats[0]["family"].as_str().unwrap()),
        "{plan}"
    );
    assert_eq!(plan["first"]["id"], seats[0]["id"]);
    assert!(plan["error"].is_null(), "{plan}");
}

#[test]
fn a_high_risk_card_keeps_the_claude_legs_as_later_fallbacks() {
    let plan = route("mimo", json!({"risk":"high"}));
    assert!(ids(&plan["legs"]).contains(&SONNET), "{plan}");
    assert_ne!(plan["seats"][0]["family"], "claude", "{plan}");
}

#[test]
fn a_high_risk_card_with_only_claude_usable_reports_the_missing_coverage() {
    let plan = route_only("gpt-6.2-sol", json!({"risk":"high"}), "claude");
    let error = plan["error"].as_str().unwrap_or_default();
    assert!(error.contains("seat coverage unmet"), "{plan}");
}

#[test]
fn subq_is_the_last_resort_and_kimi_is_no_review_leg() {
    let plan = route("gpt-6.2-sol", json!({}));
    let legs = ids(&plan["legs"]);
    let subq = legs
        .iter()
        .position(|id| *id == "opencode-go-subq-savant")
        .unwrap();
    assert!(
        legs[subq + 1..].iter().all(|id| id.contains("argon")),
        "{plan}"
    );
    let kimi = python(
        "import json, sys\nfrom plangraph.planner.legs import spawnable_legs\n\
         print(json.dumps([l.id for l in spawnable_legs() if 'review' in l.roles and 'kimi' in l.model]))",
        "",
    );
    assert_eq!(kimi, json!([]));
}

#[test]
fn the_direct_sonnet_review_command_asks_for_high_effort() {
    let command = python(
        "import json, sys\nfrom plangraph.routing_support.clients import build_standalone_fallback_command\n\
         print(json.dumps(build_standalone_fallback_command('claude', 'p', sys.argv[1], role='review')))",
        "claude-sonnet-5-6",
    );
    let command: Vec<&str> = command
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    assert!(
        command.windows(2).any(|w| w == ["--effort", "high"]),
        "{command:?}"
    );
    assert!(command
        .windows(2)
        .any(|w| w == ["--model", "claude-sonnet-5-6"]));
}
