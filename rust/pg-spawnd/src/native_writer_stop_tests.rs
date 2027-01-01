use super::*;

#[test]
fn native_writer_stop_during_fast_checks_preserves_the_session_without_another_fix_turn() {
    for fast_failures in [0, FAST_CHECK_FIXES] {
        let mut driver = Fake {
            fast_failures,
            stop_on_fast_checks: true,
            ..fake()
        };
        let record = run(&mut driver, json!({}), "brief");
        assert_eq!(record["status"], "stopped");
        assert_eq!(record["exit_code"], 10);
        assert_eq!(record["reason"], crate::writer_control::STOPPED);
        assert_eq!(record["session_id"], "same-session");
        assert!(record["result"].is_null());
        assert_ne!(
            record["fast_checks"]["output"],
            crate::writer_control::STOPPED
        );
        assert_eq!(driver.calls.len(), fast_failures + 1);
        assert_eq!(driver.reviews.len(), fast_failures + 1);
        assert_eq!(record["review"]["verdict"], "ACCEPT");
        assert!(driver.pushed.is_empty());
    }
}

#[test]
fn native_writer_stop_during_base_refresh_is_not_blocked() {
    let mut driver = Fake {
        failures: 1,
        stop_on_refresh: true,
        ..fake()
    };
    let record = run(
        &mut driver,
        json!({"landing_resume": true, "session_id": "saved-session"}),
        "brief",
    );
    assert_eq!(record["status"], "stopped");
    assert_eq!(record["exit_code"], 10);
    assert_eq!(record["reason"], crate::writer_control::STOPPED);
    assert_eq!(record["session_id"], "saved-session");
    assert!(record["result"].is_null());
    assert_eq!(driver.refreshes, 1);
    assert_eq!(driver.calls, vec![Some("saved-session".into())]);
}

#[test]
fn round_stop_is_the_round_progress_rule_capped_at_max_rounds() {
    assert_eq!(round_stop(&[3]), None);
    assert_eq!(round_stop(&[3, 2, 1]), None);
    assert_eq!(round_stop(&[3, 3, 3]), Some("no_progress"));
    assert_eq!(round_stop(&[5, 3, 2, 1]), Some("round_cap"));
    assert_eq!(round_stop(&[16, 8, 7, 6]), Some("round_cap"));
    assert_eq!(round_stop(&[16, 8, 7, 6, 5, 4, 3, 2]), Some("round_cap"));
    assert_eq!(
        high_med("HIGH a.rs:1 x\n- MED b.rs:2 y\nLOW c\nVERDICT: REQUEST_CHANGES\n"),
        2
    );
}

#[test]
fn a_resume_never_resets_the_repair_count() {
    use pg_worker_core::fix_rounds::{MAX_REPAIR_ROUNDS, MAX_REVIEW_ROUNDS};
    // A run without a batch ledger carries its reviews across resumes.
    let mut record = json!({"review_rounds": MAX_REVIEW_ROUNDS - 1});
    assert_eq!(rounds::resume_stop(&record), None);
    record["review_rounds"] = json!(MAX_REVIEW_ROUNDS);
    assert_eq!(rounds::resume_stop(&record), Some("round_cap"));
    let carried = json!({"review_rounds_carried": MAX_REVIEW_ROUNDS - 1, "review_rounds": 1});
    assert_eq!(rounds::review_rounds_used(&carried), MAX_REVIEW_ROUNDS);
    assert_eq!(rounds::resume_stop(&carried), Some("round_cap"));
    assert!(round_cap(&carried));
    // A ledger run stops at the fourth repair round, and a saved record above it from the
    // earlier limit of eight stops the same way.
    for last in [MAX_REPAIR_ROUNDS + 1, 6, 8] {
        let tracked = json!({"batch_key":"p:B", "round_item_key":"p:I",
            "native_fix_rounds":[{"writer_round": last}]});
        assert_eq!(rounds::resume_stop(&tracked), Some("round_cap"));
    }
    let tracked = json!({"batch_key":"p:B", "round_item_key":"p:I",
        "native_fix_rounds":[{"writer_round": MAX_REPAIR_ROUNDS}]});
    assert_eq!(rounds::resume_stop(&tracked), None);
}

#[test]
fn an_accepted_head_waiting_for_its_push_resumes_after_the_review_limit() {
    use pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS;
    let head = "a".repeat(40);
    // A run that spent every review and was accepted on the last one still publishes.
    let mut untracked = json!({"review_rounds": MAX_REVIEW_ROUNDS, "push_pending": head,
        "review": {"verdict": "ACCEPT", "head": head}});
    assert_eq!(rounds::resume_stop(&untracked), None);
    let mut tracked = json!({"batch_key":"p:B", "round_item_key":"p:I", "push_pending": head,
        "review": {"verdict": "ACCEPT", "head": head},
        "native_fix_rounds":[{"writer_round": MAX_REVIEW_ROUNDS}]});
    assert_eq!(rounds::resume_stop(&tracked), None);
    // For another head, without the acceptance or without the pending push it is a repair.
    for record in [&mut untracked, &mut tracked] {
        let mut other = record.clone();
        other["review"]["head"] = json!("b".repeat(40));
        assert_eq!(rounds::resume_stop(&other), Some("round_cap"));
        let mut rejected = record.clone();
        rejected["review"]["verdict"] = json!("REQUEST_CHANGES");
        assert_eq!(rounds::resume_stop(&rejected), Some("round_cap"));
        record.as_object_mut().unwrap().remove("push_pending");
        assert_eq!(rounds::resume_stop(record), Some("round_cap"));
    }
}

#[test]
fn an_accepted_check_fix_descendant_waiting_for_its_push_resumes_after_the_limit() {
    let (reviewed, fixed) = ("a".repeat(40), "c".repeat(40));
    let mut record = json!({"batch_key":"p:B", "round_item_key":"p:I", "push_pending": fixed,
        "review": {"verdict": "ACCEPT", "head": reviewed},
        "native_fix_rounds":[{"writer_round": pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS}],
        "accepted_check_fix": {"head": fixed, "reviewed_head": reviewed}});
    assert_eq!(rounds::resume_stop(&record), None);
    // A descendant that was not bound to the reviewed head is a repair.
    record["accepted_check_fix"]["reviewed_head"] = json!("d".repeat(40));
    assert_eq!(rounds::resume_stop(&record), Some("round_cap"));
}

#[test]
fn a_saved_tracked_run_at_the_limit_keeps_its_stop_and_queues_one_replan() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let directory = state.join("runs").join("run-saved");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("record.json");
    let record = json!({"run_id":"run-saved", "batch_key":"p:B", "round_item_key":"p:I",
        "round_pr":"https://forge/p/1",
        "native_fix_rounds":[{"writer_round": pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS}]});
    let reason = rounds::resume_stop(&record).unwrap();
    assert_eq!(reason, "round_cap");
    for _ in 0..2 {
        rounds::stop_saved(state, &path, &record, reason).unwrap();
    }
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["round_stop"], "round_cap");
    assert_eq!(saved["replan"], "queued");
    let jobs = std::fs::read_dir(state.join("replans")).unwrap().count();
    assert_eq!(jobs, 1);
    // A saved record with the stop refuses the next resume by it, with no new job.
    assert_eq!(rounds::resume_stop(&saved), Some("round_cap"));
}

#[test]
fn an_untracked_run_counts_reviews_kept_only_in_the_legacy_list() {
    let limit = pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS as usize;
    let record = json!({"reviews": vec![json!({}); limit]});
    assert_eq!(rounds::review_rounds_used(&record), limit as u64);
    assert_eq!(rounds::resume_stop(&record), Some("round_cap"));
    let carried = json!({"review_rounds": 1, "reviews": [{}]});
    assert_eq!(rounds::review_rounds_used(&carried), 1);
}

#[test]
fn a_completed_run_at_the_limit_is_refused_without_a_replan() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let path = state.join("record.json");
    let record = json!({"run_id":"run-done", "status":"completed", "batch_key":"p:B",
        "round_item_key":"p:I", "round_pr":"https://forge/p/1",
        "native_fix_rounds":[{"writer_round": pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS}]});
    rounds::stop_saved(state, &path, &record, "round_cap").unwrap();
    assert!(!path.exists());
    assert!(!state.join("replans").exists());
}
