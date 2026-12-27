use super::*;
use serde_json::json;

#[test]
fn delayed_completion_writes_the_verdict_bound_to_its_head() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("review-abc.pending.json");
    let request = json!({"head":"abc","run_id":"run-fixture","expected_end":3600,
        "changed_paths":["src/lib.rs"]});
    save_pending(&pending, &request).unwrap();
    let mut record = json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker","status":"running","started":0,
        "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"});
    assert!(publish(dir.path(), &pending, &request, &record)
        .unwrap()
        .is_none());
    assert!(!pending.with_extension("txt").exists());
    record["status"] = json!("completed");
    let result = publish(dir.path(), &pending, &request, &record)
        .unwrap()
        .unwrap();
    assert_eq!(result["head"], "abc");
    assert_eq!(result["verdict"], "ACCEPT");
    let text = std::fs::read_to_string(result["path"].as_str().unwrap()).unwrap();
    assert!(text.contains("HEAD: abc\n"));
    assert!(text.contains("VERDICT: ACCEPT"));
}
#[test]
fn finisher_retires_pending_receipt_and_keeps_completion_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("review-receipt.json");
    let request = json!({"head":"abc","run_id":"run-fixture","expected_end":now()+10.0,
        "changed_paths":["src/lib.rs"]});
    save_pending(&pending, &request).unwrap();
    let run = dir.path().join("runs/run-fixture/record.json");
    save_pending(
        &run,
        &json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker","status":"completed",
        "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"}),
    )
    .unwrap();
    execute(vec![
        dir.path().display().to_string(),
        pending.display().to_string(),
    ])
    .unwrap();
    assert!(pending.with_extension("txt").is_file());
    assert!(!pending.exists());
    fs::remove_file(run).unwrap();
    let result = recover(dir.path(), &pending, "abc").unwrap().unwrap();
    assert_eq!(result["run_id"], "run-fixture");
    assert_eq!(result["verdict"], "ACCEPT");
    assert!(recover(dir.path(), &pending, "abc").unwrap().is_none());
}

/// A batch restart reuses the same pending seat and its later exact-head decision.
#[test]
fn batch_review_reopens_the_same_seat_until_its_decision_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("review-receipt.json");
    let basis = json!({"head":"abc","observed_main":"def"});
    let request = json!({"head":"abc","run_id":"run-fixture","expected_end":now()+10.0,
        "changed_paths":["src/lib.rs"],"review_basis":basis});
    save_pending(&pending, &request).unwrap();
    let run = dir.path().join("runs/run-fixture/record.json");
    let mut record = json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker",
        "status":"queued","stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"});
    save_pending(&run, &record).unwrap();
    let read = || {
        recover_batch(dir.path(), &pending, "abc", &basis)
            .unwrap()
            .unwrap()
    };
    assert_eq!(read()["status"], "review_running");
    assert_eq!(read()["run_id"], "run-fixture");
    record["status"] = json!("completed");
    save_pending(&run, &record).unwrap();
    let artifact = pending.with_extension("run-fixture.txt");
    fs::create_dir(&artifact).unwrap();
    assert_eq!(read()["status"], "review_running");
    assert!(pending.exists());
    fs::remove_dir(&artifact).unwrap();
    let result = read();
    assert_eq!(result["verdict"], "ACCEPT");
    assert!(pending.exists());
    settle_batch(&pending, Some(&result)).unwrap();
    assert!(!pending.exists());
    save_pending(&pending, &request).unwrap();
    fs::remove_file(run).unwrap();
    assert_eq!(read(), result);
    assert!(!pending.exists());
}

#[test]
fn batch_review_reads_only_its_attempt_and_requires_its_basis() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("late-review-abc-step-4-attempt-2.json");
    let basis = json!({"head":"abc","base":"def"});
    let result = json!({"head":"abc","verdict":"ACCEPT","review_basis":basis});
    for name in [
        "late-review-abc.json".to_owned(),
        format!("late-review-abc-{}.json", "a".repeat(64)),
        "late-review-abc-step-4-attempt-1.json".to_owned(),
    ] {
        let old = dir.path().join(name).with_extension("ready.json");
        save_pending(&old, &result).unwrap();
    }
    let recover = || recover_batch(dir.path(), &pending, "abc", &basis);
    assert!(recover().unwrap().is_none());
    let malformed = json!({"head":"abc","run_id":"run-fixture","verdict":"ACCEPT"});
    for path in [&pending, &pending.with_extension("ready.json")] {
        save_pending(path, &malformed).unwrap();
        assert!(recover().unwrap_err().contains("review basis"));
        assert_eq!(read_pending(path).unwrap(), Some(malformed.clone()));
        remove(path).unwrap();
    }
}

#[test]
fn batch_restart_finds_an_earlier_ticket_settled_for_this_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let basis = json!({"head":"abc","base":"def"});
    let old = batch_pending(dir.path(), "abc", 4, 1).unwrap();
    save_pending(&old, &json!({"head":"abc","review_basis":basis})).unwrap();
    assert_eq!(batch_pending(dir.path(), "abc", 4, 2).unwrap(), old);
    let verdict = json!({"head":"abc","run_id":"run-fixture","verdict":"ACCEPT",
        "review_basis":basis,"batch_review_attempt":2});
    settle_batch(&old, Some(&verdict)).unwrap();
    assert_eq!(batch_pending(dir.path(), "abc", 4, 2).unwrap(), old);
    assert_ne!(batch_pending(dir.path(), "abc", 4, 3).unwrap(), old);
}

#[test]
fn batch_restart_can_settle_a_saved_verdict_with_an_unreadable_pending_file() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("review-receipt.json");
    let basis = json!({"head":"abc","base":"def"});
    let verdict =
        json!({"head":"abc","run_id":"run-fixture","verdict":"ACCEPT","review_basis":basis});
    settle_batch(&pending, Some(&verdict)).unwrap();
    fs::write(&pending, b"{").unwrap();
    let result = recover_batch(dir.path(), &pending, "abc", &basis)
        .unwrap()
        .unwrap();
    assert_eq!(result["verdict"], "ACCEPT");
    settle_batch(&pending, Some(&result)).unwrap();
    assert!(!pending.exists());
}

#[test]
fn unstarted_dispatch_expires_but_a_bound_reader_keeps_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("review-receipt.json");
    let basis = json!({"head":"abc","base":"def"});
    let mut ticket = json!({"head":"abc","run_id":"ticket","launch_ticket":"ticket",
        "writer_run":"run-writer","dispatching":true,"expected_end":now()+60.0,
        "review_basis":basis});
    let recover = || {
        recover_batch(dir.path(), &pending, "abc", &basis)
            .unwrap()
            .unwrap()
    };
    save_pending(&pending, &ticket).unwrap();
    assert_eq!(recover()["status"], "review_running");
    assert_eq!(recover()["batch_unstarted"], true);
    ticket["expected_end"] = json!(now() - 1.0);
    save_pending(&pending, &ticket).unwrap();
    assert_eq!(recover()["status"], "review_failed");
    save_pending(
        &dir.path().join("runs/run-reader/record.json"),
        &json!({"role":"review","head_sha":"abc","run_id":"run-reader","status":"running",
            "native_writer_run":"run-writer","native_review_ticket":"ticket"}),
    )
    .unwrap();
    assert_eq!(recover()["run_id"], "run-reader");
    assert_eq!(recover()["status"], "review_running");
    assert!(recover()["batch_unstarted"].is_null());
}

#[cfg(unix)]
#[test]
fn a_permission_denied_launch_can_finish_and_use_the_next_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let pending = batch_pending(dir.path(), "abc", 4, 1).unwrap();
    let basis = json!({"head":"abc","base":"def"});
    let ticket = json!({"head":"abc","run_id":"ticket","launch_ticket":"ticket",
        "writer_run":"run-writer","expected_end":now()+60.0,"review_basis":basis});
    let mut command = Command::new(dir.path());
    assert!(dispatch_batch(&mut command, &pending, ticket)
        .unwrap()
        .is_none());
    let result = recover_batch(dir.path(), &pending, "abc", &basis)
        .unwrap()
        .unwrap();
    assert_eq!(result["status"], "review_failed");
    assert!(result["reason"]
        .as_str()
        .unwrap()
        .contains("Permission denied"));
    settle_batch(&pending, Some(&result)).unwrap();
    assert_ne!(batch_pending(dir.path(), "abc", 4, 2).unwrap(), pending);
}

/// An existing artifact supplies the bytes even when another staged write would fail.
#[test]
fn published_batch_artifact_survives_a_staging_failure() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("review.run-fixture.txt");
    let text = b"HEAD: abc\nVERDICT: ACCEPT\n";
    let fail_stage = || Err(io::Error::other("fixture staging failed"));
    assert_eq!(
        reuse_or_write_artifact(&file, text, fail_stage).unwrap_err(),
        "fixture staging failed"
    );
    reuse_or_write_artifact(&file, text, || tempfile::NamedTempFile::new_in(dir.path())).unwrap();
    reuse_or_write_artifact(&file, text, fail_stage).unwrap();
    assert_eq!(fs::read(&file).unwrap(), text);
}

#[test]
fn replacement_reader_keeps_the_original_acceptance_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("late-review-abc-step-4-attempt-2.json");
    let basis = json!({"head":"abc","base":"def","diff_base":"def"});
    let completed = |id: &str, note: &str| {
        let request = json!({"head":"abc","run_id":id,"expected_end":now()+60.0,
            "changed_paths":["src/lib.rs"],"review_basis":basis});
        save_pending(&pending, &request).unwrap();
        save_pending(
            &dir.path().join("runs").join(id).join("record.json"),
            &json!({"run_id":id,"head_sha":"abc","host":"fixture-worker","status":"completed","ended":1,
                "stdout_tail":format!("{note}\nFILES READ: src/lib.rs\nVERDICT: ACCEPT")}),
        )
        .unwrap();
        recover_batch(dir.path(), &pending, "abc", &basis)
            .unwrap()
            .unwrap()
    };
    let accepted = completed("run-original", "Original review");
    assert_eq!(accepted["verdict"], "ACCEPT");
    let path = accepted["path"].as_str().unwrap();
    let original = fs::read_to_string(path).unwrap();
    let replayed = recover_batch(dir.path(), &pending, "abc", &basis)
        .unwrap()
        .unwrap();
    assert_eq!(replayed, accepted);
    settle_batch(&pending, Some(&accepted)).unwrap();
    let refreshed = completed("run-replacement", "Replacement review");
    let replacement = refreshed["path"].as_str().unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    assert!(path.ends_with("late-review-abc-step-4-attempt-2.run-original.txt"));
    assert!(replacement.ends_with("late-review-abc-step-4-attempt-2.run-replacement.txt"));
    assert!(fs::read_to_string(replacement)
        .unwrap()
        .contains("Replacement review"));
    assert_eq!(completed("run-original", "Original review"), accepted);
    let conflict = completed("run-original", "Conflicting review text");
    assert_eq!(conflict["status"], "review_failed");
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn batch_restart_rejects_late_completion_when_settlement_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let reviews = dir.path().join("reviews");
    let pending = reviews.join("late-review-abc-step-4-attempt-1.json");
    let basis = json!({"head":"abc","base":"def"});
    let deadline = now() - 60.0;
    let request = json!({"head":"abc","run_id":"run-fixture","expected_end":deadline,
        "changed_paths":["src/lib.rs"],"review_basis":basis});
    save_pending(&pending, &request).unwrap();
    receipt_lock(&pending).unwrap();
    let run = dir.path().join("runs/run-fixture/record.json");
    let mut record = json!({"run_id":"run-fixture","head_sha":"abc","status":"running","host":"fixture-worker",
        "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"});
    save_pending(&run, &record).unwrap();

    let recover = || {
        recover_batch(dir.path(), &pending, "abc", &basis)
            .unwrap()
            .unwrap()
    };
    assert_eq!(recover()["status"], "review_running");

    record["status"] = json!("completed");
    record["ended"] = json!(deadline + 1.0);
    save_pending(&run, &record).unwrap();
    let late = recover();
    assert_eq!(late["status"], "review_failed");
    assert!(late["reason"]
        .as_str()
        .unwrap()
        .contains("review deadline exceeded"));
    let ready = pending.with_extension("ready.json");
    fs::create_dir(&ready).unwrap();
    assert!(settle_batch(&pending, Some(&late)).is_err());
    fs::remove_dir(&ready).unwrap();
    assert_eq!(read_pending(&pending).unwrap(), Some(request));
    assert_eq!(recover(), late);
    assert!(!pending.with_extension("run-fixture.txt").exists());

    record["ended"] = json!(deadline);
    save_pending(&run, &record).unwrap();
    let on_time = recover();
    assert_eq!(on_time["verdict"], "ACCEPT");
}

#[test]
fn failed_run_with_accept_text_retires_without_a_verdict() {
    check_retired("failed", json!(["src/lib.rs"]));
}

#[test]
fn unreadable_review_retires_and_allows_retry() {
    check_retired("completed", json!("not a path list"));
}

fn check_retired(status: &str, paths: Value) {
    for background in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("review-receipt.json");
        let checkout = dir.path().join("checkout-fixture");
        fs::create_dir(&checkout).unwrap();
        save_pending(
            &pending,
            &json!({"head":"abc","run_id":"run-fixture",
            "expected_end":now()+10.0,"changed_paths":paths,"checkout":checkout}),
        )
        .unwrap();
        save_pending(
            &dir.path().join("runs/run-fixture/record.json"),
            &json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker","status":status,
                "stdout_tail":"FILES READ: src/lib.rs\nVERDICT: ACCEPT"}),
        )
        .unwrap();
        if background {
            execute(vec![
                dir.path().display().to_string(),
                pending.display().to_string(),
            ])
            .unwrap();
        } else {
            assert!(recover(dir.path(), &pending, "abc").unwrap().is_none());
        }
        assert!(!pending.exists());
        assert!(!checkout.exists());
        assert!(!pending.with_extension("txt").exists());
        assert!(!pending.with_extension("ready.json").exists());
        assert!(recover(dir.path(), &pending, "abc").unwrap().is_none());
    }
}

#[test]
fn weak_late_review_artifact_ends_with_the_validated_result() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("review-receipt.json");
    let request = json!({"head":"abc","run_id":"run-fixture","changed_paths":["src/lib.rs"]});
    let record = json!({"run_id":"run-fixture","head_sha":"abc","host":"fixture-worker","status":"completed","stdout_tail":"VERDICT: ACCEPT"});
    let result = publish(dir.path(), &pending, &request, &record)
        .unwrap()
        .unwrap();
    assert_eq!(result["verdict"], "no_verdict");
    let text = fs::read_to_string(result["path"].as_str().unwrap()).unwrap();
    assert!(text.ends_with("VERDICT: NO_VERDICT\n"), "{text}");
    assert!(!text.starts_with("HEAD: abc\n"), "{text}");
}
