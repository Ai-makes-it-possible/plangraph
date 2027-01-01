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
