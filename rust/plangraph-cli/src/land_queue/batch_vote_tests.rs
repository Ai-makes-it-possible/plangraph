use super::tests::fixture::{refusals, Fixture, ITEM, SLUG};
use serde_json::json;
use std::fs;

/// Write a completed review linked to the batch's stored verdict.
fn store_batch(fixture: &Fixture, head: &str, verdict: &str) {
    let root = fixture.home().join(".local/state/plangraph/runs");
    for run in ["run-writer", "run-review"] {
        fs::create_dir_all(root.join(run)).unwrap();
    }
    let answer = format!("FILES READ: src/item.rs\nVERDICT: {verdict}\nTEST-GAMING: no\n");
    let binding = json!({"base_sha":fixture.tip,"head_sha":head,"diff_sha256":"c".repeat(64)});
    let writer = json!({
        "role":"implement","run_id":"run-writer","host":"fixture",
        "batch_review_receipts":{"run-review":{
            "run_id":"run-review","head":head,"host":"fixture","verdict":verdict,"text":answer,
            "batch_vote":{"repository":SLUG,"item_keys":[ITEM]}
        }}
    });
    // The ordinary queue excludes origin copies. The explicit batch verdict
    // must still be checked against the stored completion and served identity.
    let review = json!({
        "run_id":"run-review","native_writer_run":"run-writer","role":"review","host":"fixture",
        "status":"completed","exit_code":0,"head_sha":head,"overflow_remote":true,
        "review_binding":binding,"witness_kind":"native_harness",
        "completion":{"head_sha":head,"review_binding":binding,"finish_reason":"stop"},
        "served_family":"openai","served_model":"gpt-5","stdout_tail":answer,
        "attempts":[{"status":"completed","served_model":"gpt-5","witness_kind":"native_harness"}]
    });
    for (run, record) in [("run-writer", writer), ("run-review", review)] {
        fs::write(root.join(run).join("record.json"), record.to_string()).unwrap();
    }
}

#[test]
fn batch_vote_queues_a_green_head_with_a_completed_vote() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/item.rs", "change")]);
    assert!(refusals(&fixture.run(false).unwrap(), 1).contains(&"no-vote".to_owned()));
    store_batch(&fixture, &head, "ACCEPT");
    fixture.run(true);
    assert_eq!(fixture.calls.len(), 1);
}

#[test]
fn batch_refusal_precedes_an_ordinary_passing_vote() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/item.rs", "change")]);
    fixture.review(&head, "openai", "VERDICT: PASS\n");
    store_batch(&fixture, &head, "REQUEST_CHANGES");
    assert!(refusals(&fixture.run(false).unwrap(), 1).contains(&"high".to_owned()));
}

#[test]
fn ordinary_vote_keeps_its_named_med_result_without_a_batch_vote() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/item.rs", "change")]);
    fixture.review(
        &head,
        "openai",
        "MED: Missing error context\nVERDICT: REQUEST_CHANGES\n",
    );
    fixture.run(true);
    assert_eq!(fixture.calls.len(), 1);
}
