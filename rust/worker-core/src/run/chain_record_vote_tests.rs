use super::{batch_vote, judge_batch_vote, BatchVoteDecision};
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn fixture() -> (Value, Value, String) {
    let head = "a".repeat(40);
    let binding = json!({"head_sha":head,"base_sha":"b".repeat(40),"diff_sha256":"c".repeat(64)});
    let answer = "FILES READ: src/item.rs\nVERDICT: ACCEPT\nTEST-GAMING: no\n";
    let writer = json!({
        "run_id":"run-writer","role":"implement",
        "batch_review_receipts":{"run-review":{
            "run_id":"run-review","head":head,"host":"fixture","verdict":"ACCEPT","text":answer,
            "batch_vote":{"repository":"fleet/plangraph","item_keys":["demo:ITEM"]}
        }}
    });
    let review = json!({
        "run_id":"run-review","native_writer_run":"run-writer","role":"review","host":"fixture",
        "status":"completed","exit_code":0,"head_sha":head,
        "completion":{"head_sha":head,"review_binding":binding,"finish_reason":"stop"},
        "review_binding":binding,"verdict":"pass","stdout_tail":answer,
        "served_family":"openai","served_model":"gpt-5","witness_kind":"native_harness",
        "attempts":[{"status":"completed","served_model":"gpt-5","witness_kind":"native_harness"}]
    });
    (writer, review, head)
}

#[test]
fn batch_vote_counts_only_completed_consistent_evidence_from_an_outside_family() {
    let (writer, review, head) = fixture();
    let vote = batch_vote(&writer, "run-review", &head).unwrap();
    let writers = BTreeSet::from(["anthropic".into()]);
    let judge = |review: &Value| {
        judge_batch_vote(&vote, "run-review", Some(review), &head, &writers, "openai")
    };
    assert_eq!(judge(&review), BatchVoteDecision::Counts("openai".into()));

    for (key, value) in [
        ("stdout_tail", json!("")),
        ("stdout_tail", json!("VERDICT: REQUEST_CHANGES\n")),
        ("stdout_tail", json!("VERDICT: REQUEST_CHANGES\nFILES READ: src/item.rs\nVERDICT: ACCEPT\nTEST-GAMING: no\n")),
        ("head_sha", json!("d".repeat(40))),
        ("status", json!("running")),
        ("native_writer_run", json!("run-foreign")),
        ("verdict", json!("fail")),
        ("review_binding", json!({})),
    ] {
        let mut invalid = review.clone();
        invalid[key] = value;
        assert_eq!(judge(&invalid), BatchVoteDecision::NoEvidence, "{key}");
    }
    assert_eq!(
        judge_batch_vote(
            &vote,
            "run-review",
            Some(&review),
            &head,
            &BTreeSet::from(["openai".into()]),
            "openai"
        ),
        BatchVoteDecision::NoEvidence
    );
    assert!(batch_vote(&writer, "run-review", &"d".repeat(40)).is_none());
}

#[test]
fn batch_vote_blocks_a_high_or_a_refusal_at_the_exact_head() {
    let (mut writer, mut review, head) = fixture();
    let row = &mut writer["batch_review_receipts"]["run-review"];
    let answer = "FILES READ: src/item.rs\nHIGH: Guard permits an invalid value\nVERDICT: ACCEPT\nTEST-GAMING: no\n";
    row["text"] = json!(answer);
    review["stdout_tail"] = json!(answer);
    let decide = |writer: &Value, review: &Value| {
        let vote = batch_vote(writer, "run-review", &head).unwrap();
        judge_batch_vote(
            &vote,
            "run-review",
            Some(review),
            &head,
            &BTreeSet::from(["anthropic".into()]),
            "openai",
        )
    };
    assert_eq!(decide(&writer, &review), BatchVoteDecision::Blocks);
    let row = &mut writer["batch_review_receipts"]["run-review"];
    let answer = "FILES READ: src/item.rs\nMED: Guard permits an invalid value\nVERDICT: REQUEST_CHANGES\nTEST-GAMING: no\n";
    row["text"] = json!(answer);
    row["verdict"] = json!("REQUEST_CHANGES");
    review["stdout_tail"] = json!(answer);
    review["verdict"] = json!("request_changes");
    assert_eq!(decide(&writer, &review), BatchVoteDecision::Blocks);
}

#[test]
fn batch_vote_treats_an_unreadable_review_file_as_no_evidence() {
    let (writer, _, head) = fixture();
    let vote = batch_vote(&writer, "run-review", &head).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("record.json");
    std::fs::write(&path, b"{").unwrap();
    for _ in 0..2 {
        let review = super::record_file::read_json(&path).ok();
        assert_eq!(
            judge_batch_vote(
                &vote,
                "run-review",
                review.as_ref(),
                &head,
                &BTreeSet::from(["anthropic".into()]),
                "openai"
            ),
            BatchVoteDecision::NoEvidence
        );
        if path.exists() {
            std::fs::remove_file(&path).unwrap();
        }
    }
}

#[test]
fn checked_batch_vote_requires_the_saved_answer_digest_of_the_terminal_attempt() {
    let (writer, mut review, head) = fixture();
    let vote = batch_vote(&writer, "run-review", &head).unwrap();
    let answer = review["stdout_tail"].as_str().unwrap().to_owned();
    review["checked_review_repository"] = json!("fixture");
    review["checked_review_result"] = json!({
        "version": 1, "attempt": 1, "answer_bytes": answer.len(),
        "answer_digest": crate::review_split::digest(answer.as_bytes()),
    });
    review["stdout_tail"] = Value::Null;
    let writers = BTreeSet::from(["anthropic".into()]);
    let judge = |review: &Value| {
        judge_batch_vote(&vote, "run-review", Some(review), &head, &writers, "openai")
    };
    assert_eq!(judge(&review), BatchVoteDecision::Counts("openai".into()));
    review["checked_review_result"]["attempt"] = json!(2);
    assert_eq!(judge(&review), BatchVoteDecision::NoEvidence);
}
