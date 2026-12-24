use serde_json::{json, Value};
use std::process::{Command, Stdio};

/// Run one routing-policy verb with a JSON request on its input.
fn policy(verb: &str, request: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["routing-policy", verb])
        .env(
            "PYTHONPATH",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../src"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), &request).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Coverage counts canonical families and permits a seat covering another writer part.
#[test]
fn review_seats_preserve_route_order_across_writer_parts_and_aliases() {
    let response = policy(
        "review-seats",
        json!({"legs":[["claude", "claude"],["alias", "anthropic"],["gpt", "gpt"],
                        ["alias-2", "openai"],["mimo", "xiaomi"],["subq", "subq"]],
               "writers":["claude", "openai"],"high":true,
               "canonical":{"claude":"anthropic","anthropic":"anthropic","gpt":"openai",
                            "openai":"openai","xiaomi":"xiaomi","subq":"subq"}}),
    );
    assert_eq!(response["seats"], json!([0, 2, 4]));
    assert_eq!(response["open_parts"], json!([]));
    let slots = json!({"legs":["a","b"],"weak_slots":[["b"],["a"]]});
    assert_eq!(policy("review-weak-pair", slots), json!([1, 0]));
    assert_eq!(
        response["coverage"],
        json!([
            {"leg":"claude","covers":["openai"]}, {"leg":"gpt","covers":["anthropic"]},
            {"leg":"mimo","covers":["anthropic","openai"]}
        ])
    );
    assert_eq!(
        policy(
            "review-uncovered",
            json!({"writers":[" OPENAI "],
        "seats":["anthropic", "Anthropic", "openai"],"need":2,"sensitive":true})
        ),
        json!(["openai"])
    );
}

/// Native smart review promotes its selected seats and uses the weak pair when its primary is absent.
#[test]
fn native_review_seats_retain_smart_and_weak_pair_order() {
    let request = json!({"legs":[["muse", "muse"],["subq", "subq"],["hydrogen", "gemini"],
                                 ["claude", "claude"],["argon", "gemini"]],
        "writers":["gpt"], "high":true,
        "canonical":{"muse":"muse","subq":"subq","gemini":"google","claude":"anthropic","gpt":"openai"}, "native":{
            "smart_first":true,"preferred_anthropic_writer":"hydrogen", "claude_priority":["claude"],
            "smart_order":["hydrogen", "argon", "claude"], "weak_slots":[["muse"], ["subq"]]}});
    let result = policy("review-seats", request.clone());
    assert_eq!(result["seats"], json!([3, 0]));
    assert_eq!(result["order"], json!([3, 0, 2, 4, 1]));
    assert_eq!(result["policy"], "smart_review_muse_seat");
    let mut missing = request;
    missing["legs"].as_array_mut().unwrap().remove(3);
    let result = policy("review-seats", missing);
    assert_eq!(result["seats"], json!([0, 1]));
    assert_eq!(result["policy"], "smart_review_weak_pair");
}

/// A writer named by an alias steers the choice and the coverage evidence by its family.
#[test]
fn native_review_judges_writers_by_their_canonical_family() {
    let canonical = json!({"claude":"anthropic","gemini":"google","gpt":"openai",
                           "muse":"muse","subq":"subq"});
    let mut request = json!({"legs":[["hydrogen","gemini"],["muse","muse"],["subq","subq"]],
        "writers":["claude"], "high":true, "canonical":canonical, "native":{
            "smart_first":true, "preferred_anthropic_writer":"hydrogen",
            "claude_priority":["claude-leg"], "smart_order":["hydrogen"],
            "weak_slots":[["muse"],["subq"]]}});
    let result = policy("review-seats", request.clone());
    assert_eq!(result["seats"], json!([0, 1]));
    assert_eq!(result["policy"], "smart_review_muse_seat");
    assert_eq!(
        result["coverage"],
        json!([{"leg":"hydrogen","covers":["anthropic"]}, {"leg":"muse","covers":["anthropic"]}])
    );
    request["legs"] = json!([
        ["a", "gemini"],
        ["b", "gpt"],
        ["muse", "muse"],
        ["subq", "subq"]
    ]);
    request["high"] = json!(false);
    request["native"]["smart_first"] = json!(false);
    let result = policy("review-seats", request);
    assert_eq!(result["seats"], json!([0, 1, 2, 3]));
    assert_eq!(
        result["coverage"][2],
        json!({"leg":"muse","covers":["anthropic"]})
    );
}
