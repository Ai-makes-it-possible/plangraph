//! Test exact-head review evidence at the publication boundary.
use super::fixture_tests::setup;
use serde_json::json;
use std::{fs, path::Path};

#[test]
fn readiness_refuses_damaged_exact_head_evidence_and_resolves_family_aliases() {
    let (root, mut actions, head) = setup();
    actions.host.python_src = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let review = root.path().join("runs/run-high/record.json");
    let row = json!({"run_id":"run-high","role":"review","head_sha":head,
        "status":"completed","served_family":"gpt","exit_code":0,
        "stdout_tail":"HIGH src/lib.rs:1 missing check\nVERDICT: REQUEST_CHANGES"});
    crate::late_review::save_pending(&review, &row).unwrap();
    actions.accepted_vote(&head).unwrap();
    let mut row = row;
    row["served_family"] = json!("anthropic");
    crate::late_review::save_pending(&review, &row).unwrap();
    assert!(actions
        .accepted_vote(&head)
        .unwrap_err()
        .contains("names a HIGH"));
    fs::write(&review, format!("{{\"head_sha\":\"{head}\",\"role\":")).unwrap();
    assert!(actions
        .accepted_vote(&head)
        .unwrap_err()
        .contains("unreadable"));
}

/// An earlier incomplete answer permits publication, but an earlier HIGH still refuses it.
#[test]
fn stored_review_rule_publishes_after_an_unanswered_review() {
    let (root, mut actions, head) = setup();
    actions.host.python_src = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let review = root.path().join("runs/run-first/record.json");
    let mut row = json!({"run_id":"run-first","role":"review","head_sha":head,
        "status":"completed","served_family":"anthropic","exit_code":0,
        "stdout_tail":"FILES READ: fixture.txt"});
    crate::late_review::save_pending(&review, &row).unwrap();
    let body = actions.pull_request_body(&head).unwrap();
    assert_eq!(actions.ready_pull_request(&head, &body).unwrap().pr, 7);
    row["stdout_tail"] = json!("HIGH: missing check");
    crate::late_review::save_pending(&review, &row).unwrap();
    assert!(actions
        .pull_request_body(&head)
        .unwrap_err()
        .contains("run-first"));
}
