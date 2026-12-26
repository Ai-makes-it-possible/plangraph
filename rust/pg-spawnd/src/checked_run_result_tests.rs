use super::*;
use crate::review_artifacts::publish;
use pg_worker_core::run::record::Status;
use std::fs;

/// A remote-free disposable clone retains the registered source's exact review identity.
#[test]
fn registered_source_binds_a_disposable_checkout_at_the_requested_head() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    let checkout = root.path().join("review");
    fs::create_dir(&source).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        let out = pg_worker_core::git_test_support::command(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&source, &["init", "-q"]);
    git(&source, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&source, &["rev-parse", "HEAD"]);
    fs::write(source.join("fixture.txt"), "change").unwrap();
    git(&source, &["add", "fixture.txt"]);
    git(&source, &["commit", "-qm", "head"]);
    let head = git(&source, &["rev-parse", "HEAD"]);
    git(root.path(), &["clone", "-q", "--shared", "repo", "review"]);
    git(&checkout, &["checkout", "--detach", &head]);
    git(&checkout, &["remote", "remove", "origin"]);
    let repos = serde_json::from_value(json!({"fixture": {
        "root":source,"worktrees_root":root.path(),"remote":"https://example.invalid/demo/repo",
        "import_roots":[],"cache_env":{}
    }}))
    .unwrap();
    let card = json!({"diff_ref":{"repo":source,"base":base,"head":head}});
    assert_eq!(
        repository_in(&card, &checkout, &repos).as_deref(),
        Some("fixture")
    );
    let registered = json!({"diff_ref":{"repo_id":"fixture","base_sha":base,"head_sha":head}});
    assert_eq!(
        repository_in(&registered, &checkout, &repos).as_deref(),
        Some("fixture")
    );
    let dispatch = crate::cli_review::Dispatch::new(&checkout, head.clone(), &card["diff_ref"])
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let binding = dispatch.binding.unwrap();
    let mut terminal = json!({"run_id":"run-review","host":"fixture","role":"review","exit_code":0,
        "generation":1,"item_key":"demo:ONE","head_sha":head,"review_binding":binding,
        "completion":{"review_binding":binding},"attempts":[{"status":"completed",
        "witness_kind":"cli_reported","served_model":"gemini-4-hydrogen-high","served_family":"google",
        "finish_reason":"stop"}]});
    admit_with_repository(&mut terminal, &checkout, || {
        repository_in(&registered, &checkout, &repos)
    });
    let answer = format!("FILES READ: fixture.txt\nHEAD: {head}\nVERDICT: PASS\n");
    let accepted = result(&terminal, &answer, &BTreeSet::new()).unwrap();
    let state = root.path().join("state");
    let run = state.join("runs/run-review");
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("record.json"), terminal.to_string()).unwrap();
    let record = RunRecord::read(&state, "run-review").unwrap();
    seal(&state, &record, &accepted).unwrap();
    git(&checkout, &["checkout", "--detach", &base]);
    assert_eq!(repository_in(&card, &checkout, &repos), None);
    fs::remove_dir_all(checkout).unwrap();
    let saved: Value =
        serde_json::from_slice(&sealed_bytes(&run.join("checked-review-1.json")).unwrap()).unwrap();
    assert_eq!(saved["repository"], "fixture");
    assert_eq!(saved["head"], head);
    assert_eq!(saved["answer"], answer);
}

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
