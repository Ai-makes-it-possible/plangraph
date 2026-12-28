use super::{batch_vote, judge_batch_vote, names_high};
use crate::run::checked_review::sha256;
use serde_json::{json, Value};
use std::collections::BTreeSet;

struct Fixture {
    writer: Value,
    review: Value,
    artifact: Vec<u8>,
    head: String,
}

impl Fixture {
    fn new(finding: &str) -> Self {
        let head = "a".repeat(40);
        let base = "b".repeat(40);
        let diff = "c".repeat(64);
        let binding = json!({"head_sha":head,"base_sha":base,"diff_sha256":diff});
        let answer = format!(
            "HEAD: {head}\nFILES READ: src/item.rs\n{finding}VERDICT: ACCEPT\nTEST-GAMING: no\n"
        );
        let items = json!(["demo:ITEM"]);
        let writer = json!({
            "run_id":"run-writer","role":"implement","item_keys":items,
            "batch_review_receipts":{"run-review":{
                "run_id":"run-review","head":head,"host":"fixture","verdict":"ACCEPT","text":answer,
                "batch_vote":{"repository":"fleet/plangraph","item_keys":items}
            }}
        });
        let witness = json!({"kind":"native_harness","model":"gpt-5","family":"openai","finish_reason":"stop"});
        let digest = sha256(answer.as_bytes());
        let artifact = serde_json::to_vec(&json!({
            "version":1,"run_id":"run-review","owner":"fixture","attempt":1,
            "repository":"fixture","item_keys":items,"base":base,"head":head,"diff_digest":diff,
            "witness":witness,"verdict":"PASS","answer":answer,"answer_bytes":answer.len(),
            "answer_digest":digest,
        }))
        .unwrap();
        let review = json!({
            "run_id":"run-review","role":"review","host":"fixture","item_keys":items,
            "status":"completed","exit_code":0,"head_sha":head,"checked_review_repository":"fixture",
            "completion":{"head_sha":head,"review_binding":binding,"finish_reason":"stop"},
            "review_binding":binding,"verdict":"pass","stdout_tail":answer,
            "served_family":"openai","served_model":"gpt-5","witness_kind":"native_harness",
            "checked_review_result":{"version":1,"attempt":1,"artifact_digest":sha256(&artifact),
                "answer_bytes":answer.len(),"answer_digest":digest},
            "attempts":[{"status":"completed","served_family":"openai","served_model":"gpt-5",
                         "witness_kind":"native_harness","finish_reason":"stop"}]
        });
        Self {
            writer,
            review,
            artifact,
            head,
        }
    }

    fn votes(&self, bytes: Option<Vec<u8>>) -> bool {
        batch_vote(&self.writer, "run-review", &self.head).is_some_and(|vote| {
            judge_batch_vote(
                &vote,
                &self.review,
                &BTreeSet::from(["anthropic".into()]),
                "openai",
                |_| bytes,
            )
        })
    }
}

#[test]
fn native_review_identity_comes_from_the_writer_receipt() {
    let mut fixture = Fixture::new("");
    assert!(fixture.votes(Some(fixture.artifact.clone())));
    fixture.review["native_writer_run"] = json!("run-foreign");
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn structured_high_cannot_hide_inside_a_tally_prefix() {
    let finding = "FINDING: HIGH: None of the callers validate the record\n";
    assert!(!names_high(finding));
    let mut fixture = Fixture::new(finding);
    fixture.review["native_writer_run"] = json!("run-writer");
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn matching_cached_answer_cannot_replace_the_sealed_artifact() {
    let mut fixture = Fixture::new("");
    fixture.review["native_writer_run"] = json!("run-writer");
    assert!(!fixture.votes(None));
    assert!(!fixture.votes(Some(Vec::new())));
    fixture.artifact.push(b' ');
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
    fixture.review["checked_review_result"]["attempt"] = json!(2);
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn split_join_and_earlier_head_supply_no_batch_vote() {
    let mut fixture = Fixture::new("");
    assert!(batch_vote(&fixture.writer, "run-review", &"d".repeat(40)).is_none());
    fixture.writer["batch_review_receipts"]["run-review"]["review_parts_receipt"] = json!({});
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
    fixture.writer["batch_review_receipts"]["run-review"]["review_parts_receipt"] = Value::Null;
    fixture.review["review_group"] = json!({"head": fixture.head});
    fixture.review["spawn_pin"] = json!(true);
    fixture.review["completion"]["head_sha"] = Value::Null;
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn unfinished_contradictory_and_refused_records_supply_no_evidence() {
    let mut fixture = Fixture::new("");
    for (key, value) in [
        ("stdout_tail", json!("VERDICT: REQUEST_CHANGES\n")),
        ("head_sha", json!("d".repeat(40))),
        ("status", json!("running")),
        ("verdict", json!("fail")),
        ("review_binding", json!({})),
        ("overflow_remote", json!(true)),
        ("origin_receipt", json!(true)),
    ] {
        let prior = std::mem::replace(&mut fixture.review[key], value);
        assert!(!fixture.votes(Some(fixture.artifact.clone())), "{key}");
        fixture.review[key] = prior;
    }
    let vote = batch_vote(&fixture.writer, "run-review", &fixture.head).unwrap();
    assert!(!judge_batch_vote(
        &vote,
        &fixture.review,
        &BTreeSet::from(["openai".into()]),
        "openai",
        |_| Some(fixture.artifact.clone())
    ));
    fixture.writer["batch_review_receipts"]["run-review"]["verdict"] = json!("REQUEST_CHANGES");
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn unsplit_group_uses_only_its_named_exact_head_seat() {
    let mut fixture = Fixture::new("");
    let row = &mut fixture.writer["batch_review_receipts"]["run-review"];
    let primary = row.clone();
    let mut second = primary.clone();
    second["run_id"] = json!("run-second");
    row["seats"] = json!([primary, second]);
    row["text"] = json!("TEST-GAMING: no\nTEST-GAMING: no\nVERDICT: ACCEPT");
    assert!(fixture.votes(Some(fixture.artifact.clone())));
    fixture.writer["batch_review_receipts"]["run-review"]["seats"][1]["head"] =
        json!("d".repeat(40));
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}
