use super::binary;
use serde_json::{json, Value};
use std::process::{Command, Stdio};

#[path = "../../../test_support/python.rs"]
pub(super) mod test_python;

fn catalog(mode: &str, input: &Value) -> Value {
    let mut child = Command::new(binary::spawnd())
        .args(["routing-catalog", mode])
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
fn catalog_projection_shares_alias_precedence_and_preserves_writer_snapshot() {
    let rows = json!([
        {"id":"codex/fixture","tier":"credit","aa_intelligence":57.0},
        {"model_id":"alias","provider_id":"codex","upstream_id":"fixture","tier":"paid","aa_intelligence":18.0},
        {"id":"fallback","harness":"agy","upstream_id":"gemini-fixture","tier":"free","aa_intelligence":42.0},
        {"id":"cxa/gpt-6-sol-xhigh","tier":"subscription","aa_intelligence":51.0},
        {"id":"opencode-go/probe","tier":"subscription","aa_intelligence":null},
        {"id":"duplicate","provider_id":"agy","upstream_id":"gemini-fixture","tier":"paid","aa_intelligence":17.0}
    ]);
    let legs = json!([
        {"id":"cx-gpt-6.2-sol-medium","harness":"codex","model":"unscored-sol","roles":["implement"]},
        {"id":"fixture-writer","harness":"codex","model":"fixture","roles":["implement","review"]},
        {"id":"fixture-review","harness":"agy","model":"gemini-fixture","roles":["review"]},
        {"id":"unscored","harness":"opencode","model":"opencode-go/probe","roles":["implement"]}
    ]);
    let tiers = catalog("tiers", &rows);
    assert_eq!(tiers["codex/fixture"], "credit");
    assert_eq!(tiers["agy/gemini-fixture"], "free");
    let scores = catalog("scores", &json!({"rows":rows,"legs":legs}));
    assert_eq!(
        scores,
        json!({
            "cx-gpt-6.2-sol-medium":51.0,"fixture-writer":57.0,"fixture-review":42.0,"unscored":null
        })
    );
    let writers = catalog(
        "writer-snapshot",
        &json!({
            "rows":rows,"legs":legs,"served":["fixture-writer"],
            "skipped":{"cx-gpt-6.2-sol-medium":"limited","fixture-writer":"stale reason"}
        }),
    );
    assert_eq!(
        writers,
        json!([
            {"id":"cx-gpt-6.2-sol-medium","aa_intelligence":51.0,"served":false,"unavailable_reason":"limited"},
            {"id":"fixture-writer","aa_intelligence":57.0,"served":true,"unavailable_reason":null},
            {"id":"unscored","aa_intelligence":null,"served":false,"unavailable_reason":null}
        ])
    );
}

#[test]
fn catalog_scores_use_seeded_intelligence_for_registered_writers() {
    let snapshot = test_python::command()
        .args([
            "-c",
            "from dataclasses import asdict\n\
             import json\n\
             from plangraph.planner.legs import DEFAULT_LEGS\n\
             from plangraph.routing_support.resolver import get_catalog_models\n\
             print(json.dumps(dict(rows=get_catalog_models(), legs=[asdict(leg) for leg in DEFAULT_LEGS])))",
        ])
        .output()
        .unwrap();
    assert!(snapshot.status.success(), "{snapshot:?}");
    let scores = catalog("scores", &serde_json::from_slice(&snapshot.stdout).unwrap());
    assert!(scores["cx-gpt-6.2-sol-medium"].as_f64().unwrap() >= 50.0);
    assert!(scores["cx-gpt-6.2-astra"].as_f64().unwrap() >= 50.0);
    assert_eq!(scores["mimo-v2.6-pro"], 46.0);
    assert_eq!(scores["agy-gemini-4-hydrogen-high"], Value::Null);
}

/// Route ranking keeps refusal order and preserves the order of candidates in the same tier.
#[test]
fn stored_card_candidates_keep_admitted_tier_order_and_typed_reasons() {
    let candidates = json!([
        [{"id":"paid","model":"opencode-go/paid","harness":"opencode","family":"mimo","tier":"paid","windows":["128k"]}, true, false, null, 0],
        [{"id":"unavailable","model":"opencode-go/unavailable","harness":"opencode","family":"muse","tier":"free","windows":["128k"]}, true, false, null, 1],
        [{"id":"expired","model":"other/expired","harness":"opencode","family":"other","tier":"free","windows":["128k"]}, false, false, null, 1],
        [{"id":"free","model":"opencode-go/free","harness":"opencode","family":"muse","tier":"free","windows":["128k"]}, true, false, null, 1],
        [{"id":"small","model":"other/small","harness":"opencode","family":"other","tier":"free","windows":["128k"],"max_request_tokens":30000}, true, false, null, 1],
        [{"id":"same","model":"opencode-go/same","harness":"opencode","family":"mimo","tier":"free","windows":["128k"]}, true, false, null, 0]
    ]);
    let answer = catalog(
        "route-card",
        &json!({"candidates":candidates,"effective":40000,
        "window_class":"128k", "window_share":70400,"window_limit":1000000,"share_percent":55,
        "serving_windows":["1m"],"per_leg":false,"largest_window":"1m","research":false,
        "low_risk":false,"no_train":false,"web_required":false,"unavailable":["unavailable"],"exclude_families":[],
        "role":null,"writer_order":[],"tiers":["free","paid"],"low_risk_only":[],
        "reasons":[], "unbound":{"request_bound_malformed":1}}),
    );
    assert_eq!(answer["eligible"], json!([3, 5, 0]));
    assert_eq!(
        answer["dropped"],
        json!([
            ["request_bound_malformed", 1],
            ["unavailable", 1],
            ["disabled", 1],
            ["max_request_tokens", 1]
        ])
    );
    assert!(answer["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "excluded 1 legs: max_request_tokens"));
}

/// An authorized store read goes through native ranking and retains the stored-card route shape.
#[test]
fn keeper_route_reads_the_authorized_card_before_ranking() {
    let output = test_python::command()
        .env("PLANGRAPH_LIFECYCLE_PUBLISHER", binary::spawnd())
        .args(["-c", r#"
import json
from dataclasses import asdict
from plangraph.planner.legs import Leg
from plangraph.planner.service import route_for_card

class Store:
    def get_card(self, principal, key):
        assert principal == 'fixture-reader' and key == 'fixture:card'
        return {'estimate_tokens': 90000}

legs = (Leg('paid', 'paid', 'opencode', 'fixture/paid', 'mimo', ('256k',), 120000, False),
        Leg('capped', 'free', 'opencode', 'fixture/capped', 'mimo', ('256k',), 80000, False),
        Leg('free', 'free', 'qodercli', 'fixture/free', 'qwen', ('256k',), 150000, False))
print(json.dumps(asdict(route_for_card(Store(), 'fixture-reader', 'fixture:card', legs=legs, view=object()))))
"#])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["window_class"], "256k");
    assert_eq!(plan["harness"], "qodercli");
    assert_eq!(plan["legs"][0]["id"], "free");
    assert_eq!(plan["legs"][1]["id"], "paid");
    assert_eq!(
        plan["reasons"],
        json!(["excluded 1 legs: max_request_tokens"])
    );
}

/// Restore measured siblings within their slots and let native policy order only admitted rows.
#[test]
fn final_route_order_preserves_benchmark_slots_and_sensitive_review_priority() {
    let mut request = json!({
        "role":"review", "large_context":false, "source":"benchmark", "native_review":false,
        "sensitive_review":true, "has_diff":true, "writers":["gemini"], "writer_order":[], "tiers":["free","subscription"],
        "input_order":["early","middle","later","prior","claude"],
        "review_order":["prior","middle","later","early","claude"], "last_review":[], "low_risk_only":[], "claude_fallbacks":["claude"],
        "legs":[["later","mimo","subscription",false,0,true,true],
                 ["middle","gemini","subscription",false,1,true,true],
                 ["early","mimo","subscription",false,0,true,true],
                 ["prior","muse","free",false,1,false,false],
                 ["claude","claude","subscription",true,2,false,false]]
    });
    assert_eq!(
        catalog("final-order", &request),
        json!({"order":[3,2,1,0,4],"source":"benchmark"})
    );
    request["native_review"] = json!(true);
    assert_eq!(
        catalog("final-order", &request),
        json!({"order":[4,3,1,0,2],"source":"operator-order"})
    );
    request["writers"] = json!(["openai"]);
    assert_eq!(
        catalog("final-order", &request),
        json!({"order":[3,1,0,2,4],"source":"operator-order"})
    );
}
