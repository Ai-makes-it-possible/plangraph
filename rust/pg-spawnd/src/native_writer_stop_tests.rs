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
    assert_eq!(round_stop(&[3], Some(3)), None);
    assert_eq!(round_stop(&[3, 2, 1], Some(3)), None);
    assert_eq!(round_stop(&[3, 3, 3], Some(3)), Some("no_progress"));
    assert_eq!(round_stop(&[5, 3, 2, 1], Some(3)), Some("round_cap"));
    assert_eq!(round_stop(&[16, 8, 7, 6], Some(3)), Some("round_cap"));
    assert_eq!(
        round_stop(&[16, 8, 7, 6, 5, 4, 3, 2], Some(3)),
        Some("round_cap")
    );
    assert_eq!(
        high_med("HIGH a.rs:1 x\n- MED b.rs:2 y\nLOW c\nVERDICT: REQUEST_CHANGES\n"),
        2
    );
}

#[test]
fn a_resume_never_resets_the_repair_count() {
    use pg_worker_core::fix_rounds::{MAX_REPAIR_ROUNDS, MAX_REVIEW_ROUNDS};
    // A run without a batch ledger carries its reviews across resumes.
    let mut record = json!({"round_limit": 3, "review_rounds": MAX_REVIEW_ROUNDS - 1});
    assert_eq!(rounds::resume_stop(&record), None);
    record["review_rounds"] = json!(MAX_REVIEW_ROUNDS);
    assert_eq!(rounds::resume_stop(&record), Some("round_cap"));
    let carried = json!({"round_limit": 3, "review_rounds_carried": MAX_REVIEW_ROUNDS - 1, "review_rounds": 1});
    assert_eq!(rounds::review_rounds_used(&carried), MAX_REVIEW_ROUNDS);
    assert_eq!(rounds::resume_stop(&carried), Some("round_cap"));
    assert!(round_cap(&carried));
    // A ledger run stops at the fourth repair round, and a saved record above it from the
    // earlier limit of eight stops the same way.
    for last in [MAX_REPAIR_ROUNDS + 1, 6, 8] {
        let tracked = json!({"round_limit": 3, "batch_key":"p:B", "round_item_key":"p:I",
            "native_fix_rounds":[{"writer_round": last}]});
        assert_eq!(rounds::resume_stop(&tracked), Some("round_cap"));
    }
    let tracked = json!({"round_limit": 3, "batch_key":"p:B", "round_item_key":"p:I",
        "native_fix_rounds":[{"writer_round": MAX_REPAIR_ROUNDS}]});
    assert_eq!(rounds::resume_stop(&tracked), None);
}

#[test]
fn an_accepted_head_waiting_for_its_push_resumes_after_the_review_limit() {
    use pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS;
    let head = "a".repeat(40);
    // A run that spent every review and was accepted on the last one still publishes.
    let mut untracked = json!({"round_limit": 3, "review_rounds": MAX_REVIEW_ROUNDS, "push_pending": head,
        "review": {"verdict": "ACCEPT", "head": head}});
    assert_eq!(rounds::resume_stop(&untracked), None);
    let mut tracked = json!({"round_limit": 3, "batch_key":"p:B", "round_item_key":"p:I", "push_pending": head,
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
    let mut record = json!({"round_limit": 3, "batch_key":"p:B", "round_item_key":"p:I", "push_pending": fixed,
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
    let record = json!({"round_limit": 3, "run_id":"run-saved", "batch_key":"p:B", "round_item_key":"p:I",
        "round_pr":"https://forge/p/1",
        "native_fix_rounds":[{"writer_round": pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS}]});
    let reason = rounds::resume_stop(&record).unwrap();
    assert_eq!(reason, "round_cap");
    std::fs::write(&path, record.to_string()).unwrap();
    for _ in 0..2 {
        rounds::stop_saved(state, &path, &record, &receipt()).unwrap();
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
    let record = json!({"round_limit": 3, "reviews": vec![json!({}); limit]});
    assert_eq!(rounds::review_rounds_used(&record), limit as u64);
    assert_eq!(rounds::resume_stop(&record), Some("round_cap"));
    let carried = json!({"round_limit": 3, "review_rounds": 1, "reviews": [{}]});
    assert_eq!(rounds::review_rounds_used(&carried), 1);
}

#[test]
fn a_completed_run_at_the_limit_is_refused_without_a_replan() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let path = state.join("record.json");
    let record = json!({"round_limit": 3, "run_id":"run-done", "status":"completed", "batch_key":"p:B",
        "round_item_key":"p:I", "round_pr":"https://forge/p/1",
        "native_fix_rounds":[{"writer_round": pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS}]});
    rounds::stop_saved(state, &path, &record, &receipt()).unwrap();
    assert!(!path.exists());
    assert!(!state.join("replans").exists());
}

fn receipt() -> rounds::Proof<'static> {
    rounds::Proof::Receipt(rounds::Receipt::verified())
}

/// The walk over the journals of runs started before the limit: every command decision equals
/// the earlier rule, whatever the rounds, and nothing is saved or queued for them.
#[test]
fn a_run_without_the_limit_field_is_decided_as_the_earlier_rule_did() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("record.json");
    for last in 0..=10u64 {
        for reviews in 0..=10u64 {
            let tracked = json!({"batch_key":"p:B", "round_item_key":"p:I", "round_pr":"https://forge/p/1",
                "native_fix_rounds":[{"writer_round": last}], "review_rounds": reviews});
            let earlier = (last >= 8).then_some("round_cap");
            assert_eq!(rounds::resume_stop(&tracked), earlier, "{last}");
            assert_eq!(rounds::at_cap(&tracked), last >= 8);
            let untracked = json!({"review_rounds": reviews, "reviews": vec![json!({}); 10]});
            assert_eq!(rounds::review_rounds_used(&untracked), reviews);
            assert_eq!(
                rounds::resume_stop(&untracked),
                None,
                "an earlier run has no ledger stop: {reviews}"
            );
            assert_eq!(round_cap(&untracked), reviews >= 8);
            for proof in [
                receipt(),
                rounds::Proof::Checkpoint(rounds::Checkpoint::exhausted()),
            ] {
                assert!(rounds::final_stop(&tracked, &proof).is_err());
                rounds::stop_saved(dir.path(), &path, &tracked, &proof).unwrap();
            }
        }
    }
    assert!(!path.exists());
    assert!(!dir.path().join("replans").exists());
    for counts in [
        vec![3],
        vec![3, 2, 1],
        vec![5, 3, 2, 1, 1, 1, 1],
        vec![9, 8, 7, 6, 5, 4, 3, 2],
    ] {
        let earlier = if counts.len() >= 8 {
            Some("round_cap")
        } else {
            crate::round_progress::stop_reason_within(&counts, counts.len() as u64, false, 0, 8)
        };
        assert_eq!(round_stop(&counts, None), earlier, "{counts:?}");
    }
}

/// A handoff behind a waiting stall job stays pending, is retried by the next resume, and is
/// queued once the terminal job of the same content exists.
#[test]
fn a_handoff_behind_a_pending_stall_job_stays_pending_until_its_own_job_exists() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let directory = state.join("runs").join("run-saved");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("record.json");
    let pr = "https://forge/p/1";
    crate::round_replan::enqueue_stall(state, "p:B", "p:I", pr, 1, "no_progress")
        .ok()
        .unwrap();
    let record = json!({"run_id":"run-saved", "round_limit": 3, "batch_key":"p:B",
        "round_item_key":"p:I", "round_pr": pr,
        "native_fix_rounds":[{"writer_round": pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS}]});
    std::fs::write(&path, record.to_string()).unwrap();
    rounds::stop_saved(state, &path, &record, &receipt()).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["replan"], "pending");
    assert_eq!(saved["round_stop"], "round_cap");
    assert!(!crate::round_replan::terminal_exists(state, "p:B", pr));
    // The stall job reports; the next resume saves the handoff of its own.
    for entry in std::fs::read_dir(state.join("replans")).unwrap() {
        let file = entry.unwrap().path();
        let mut job: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        job["report"] = json!("sent");
        job["plan"] = json!({});
        std::fs::write(&file, job.to_string()).unwrap();
    }
    rounds::stop_saved(state, &path, &saved, &receipt()).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["replan"], "queued");
    assert!(crate::round_replan::terminal_exists(state, "p:B", pr));
}

/// The claim watch reads a step list only when its binding names it and no step is in flight.
#[test]
fn a_step_list_the_binding_does_not_name_is_not_a_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    assert!(pg_spawnd::batch_steps_cli::verified_journal(dir.path()).is_err());
    std::fs::write(dir.path().join("batch-steps.json"), "{\"rows\":[]}").unwrap();
    assert!(pg_spawnd::batch_steps_cli::verified_journal(dir.path()).is_err());
}

/// A run that ended (a quota stop, a failure) without a landing-stop file keeps its ledger stop on
/// a resume: the ended record is the evidence, the replan is filed and only the replan fields of
/// the record change.
#[test]
fn an_ended_run_without_a_landing_stop_file_settles_its_replan() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let path = state.join("record.json");
    let record = json!({"round_limit": 3, "run_id":"run-ended", "status":"failed", "exit_code": 5,
        "ended": 7, "batch_key":"p:B", "round_item_key":"p:I", "round_pr":"https://forge/p/1",
        "native_fix_rounds":[{"writer_round": pg_worker_core::fix_rounds::MAX_REVIEW_ROUNDS}]});
    std::fs::write(&path, record.to_string()).unwrap();
    assert!(crate::writer_control::stop_receipt(&path).is_err());
    let reason = rounds::resume_stop(&record).unwrap();
    rounds::stop_saved(state, &path, &record, &rounds::Proof::Live(reason)).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["replan_state"]["state"], "filed");
    assert_eq!(
        (&saved["status"], &saved["exit_code"], &saved["ended"]),
        (&json!("failed"), &json!(5), &json!(7))
    );
    assert_eq!(std::fs::read_dir(state.join("replans")).unwrap().count(), 1);
}
