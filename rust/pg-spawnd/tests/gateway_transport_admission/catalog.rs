use super::binary;
use serde_json::{json, Value};
use std::process::{Command, Stdio};

#[path = "../../../test_support/python.rs"]
mod test_python;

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
