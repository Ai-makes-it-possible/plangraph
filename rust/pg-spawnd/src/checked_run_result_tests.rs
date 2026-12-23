use super::*;
use crate::review_artifacts::publish;
use pg_worker_core::run::record::Status;
use std::fs;

/// An exact-head seat can use only the complete answer rendered from its closed stream.
#[test]
fn scoped_review_publication_refuses_a_saved_tail_without_a_complete_answer() {
    let state = tempfile::tempdir().unwrap();
    let run = state.path().join("runs/run-fixture");
    fs::create_dir_all(&run).unwrap();
    let log = run.join("live.log");
    let head = "a".repeat(40);
    let answer = format!("HEAD: {head}\nFILES READ: src/lib.rs\nVERDICT: PASS\nTEST_GAMING: no\n");
    let result_frame = json!({"type":"result","is_error":false,"result":answer});
    let base = json!({
        "run_id":"run-fixture","role":"review","status":"completed","head_sha":head,
        "live_log":log,"chosen_leg":{"id":"fixture-claude","harness":"claude"},
        "review_binding":{"base_sha":"b".repeat(40),"head_sha":head,"diff_sha256":"c".repeat(64)},
        "stdout_tail":answer,
    });
    fs::write(run.join("record.json"), base.to_string()).unwrap();
    let mut record = RunRecord::read(state.path(), "run-fixture").unwrap();
    fs::write(&log, result_frame.to_string()).unwrap();
    publish(
        state.path(),
        &mut record,
        Status::Completed,
        &BTreeSet::new(),
    );
    assert_ne!(record.get("review_result"), Some(&json!("verdict")));

    fs::write(&log, format!("{result_frame}\n")).unwrap();
    record.set("stdout_tail", json!("diagnostic output"));
    publish(
        state.path(),
        &mut record,
        Status::Completed,
        &BTreeSet::new(),
    );
    assert_eq!(record.get("review_result"), Some(&json!("verdict")));
}

/// A terminal artifact binds its complete answer to the actual admitted attempt.
#[test]
fn checked_review_capture_requires_the_current_attempt_witness() {
    let state = tempfile::tempdir().unwrap();
    let run = state.path().join("runs/run-fixture");
    fs::create_dir_all(&run).unwrap();
    let log = run.join("live.log");
    let head = "a".repeat(40);
    let binding = json!({
        "base_sha":"b".repeat(40), "head_sha":head, "diff_sha256":"c".repeat(64),
    });
    let answer = format!(
        "{}HEAD: {head}\nVERDICT: REQUEST_CHANGES\n",
        "fixture review line.\n".repeat(2_500),
    );
    let result_frame = json!({"type":"result","is_error":false,"result":answer});
    let base = json!({
        "run_id":"run-fixture","role":"review","status":"completed","exit_code":0,
        "host":"fixture-owner","item_key":"example:ONE","head_sha":head,
        "live_log":log,"chosen_leg":{"id":"fixture-claude","harness":"claude"},
        "review_binding":binding,"completion":{"review_binding":binding},
        "checked_review_repository":"fixture-repo",
        "attempts":[
            {"status":"completed","witness_kind":"cli_reported","served_family":"anthropic",
             "served_model":"claude-sonnet-5-5","finish_reason":"stop"},
            {"status":"completed"}
        ],
        "stdout_tail":"VERDICT: PASS"
    });
    fs::write(run.join("record.json"), base.to_string()).unwrap();
    fs::write(&log, format!("{result_frame}\n")).unwrap();
    let mut record = RunRecord::read(state.path(), "run-fixture").unwrap();
    publish(
        state.path(),
        &mut record,
        Status::Completed,
        &BTreeSet::new(),
    );
    let path = run.join("checked-review-2.json");
    assert!(!path.exists());

    let first = &base["attempts"][0];
    record.set("attempts", json!([first, first]));
    publish(
        state.path(),
        &mut record,
        Status::Completed,
        &BTreeSet::new(),
    );
    let stored = pg_spawnd::record_file::read_json(&path).unwrap();
    assert_eq!(stored["attempt"], 2);
    assert_eq!(stored["run_id"], "run-fixture");
    assert_eq!(stored["answer"], answer);
    assert_eq!(stored["verdict"], "REQUEST_CHANGES");
    assert_eq!(stored["witness"]["family"], "anthropic");
    assert!(record.get("checked_review_result").unwrap()["artifact_digest"].is_string());

    let changed = json!({"type":"result","is_error":false,"result":format!(
        "HEAD: {head}\nVERDICT: FAIL\n"
    )});
    fs::write(&log, format!("{changed}\n")).unwrap();
    publish(
        state.path(),
        &mut record,
        Status::Completed,
        &BTreeSet::new(),
    );
    assert_eq!(
        record.get("checked_review_gap"),
        Some(&json!("artifact_refused"))
    );
    assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), stored);
}

/// A formatted exact head is accepted and any second unquoted head refuses the evidence.
#[test]
fn checked_answer_requires_one_canonical_head_after_redaction() {
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    let path = "src/long_review_scope_with_numeric_identity29_tests.rs";
    let binding = json!({"base_sha":base,"head_sha":head,"diff_sha256":"c".repeat(64)});
    let record = json!({"role":"review","exit_code":0,"head_sha":head,"run_id":"run-seat","host":"owner",
        "item_key":"example:ONE","checked_review_repository":"demo","checked_review_paths":[path],
        "review_binding":binding,"completion":{"review_binding":binding},
        "attempts":[{"status":"completed","witness_kind":"cli_reported","served_family":"anthropic",
            "served_model":"fixture","finish_reason":"stop"}]});
    let good = format!(
        "  - **head:** `{head}`
FILES READ: {path}
VERDICT: PASS
"
    );
    let artifact = result(&record, &good, &BTreeSet::new()).expect("formatted checked review");
    assert_eq!(artifact["answer"], good);
    // A lost append of this attempt leaves its answer unproven; an earlier attempt's does not.
    let mut lost = record.clone();
    lost["events"] = json!([{"event":"live_log_error"}]);
    assert!(result(&lost, &good, &BTreeSet::new()).is_none());
    lost["events"] = json!([{"event":"live_log_error"},{"event":"review_quota_fallthrough"}]);
    assert!(result(&lost, &good, &BTreeSet::new()).is_some());
    let wrong = format!(
        "{good}    **HeAd**: {}
",
        "d".repeat(40)
    );
    assert!(result(&record, &wrong, &BTreeSet::new()).is_none());
    let pem_label = "PRIVATE KEY";
    let redacted = format!("-----BEGIN {pem_label}-----\n{good}");
    assert!(result(&record, &redacted, &BTreeSet::new()).is_none());
    let mut invalid = record.clone();
    invalid["attempts"][0]["served_model"] = json!(" Null ");
    assert!(result(&invalid, &good, &BTreeSet::new()).is_none());
}

/// A native Sol attempt witnessed by its Codex session can be sealed like any other seat.
#[test]
fn codex_session_attempt_is_a_serving_witness() {
    let attempt = json!({"status":"completed","witness_kind":"codex_session","served_family":"openai",
        "served_model":"gpt-6.2-sol","finish_reason":"stop"});
    assert_eq!(serving_witness(&attempt).unwrap()["kind"], "codex_session");
}
