use super::*;

#[path = "late/reconcile.rs"]
mod reconcile;

#[test]
fn ready_reserves_the_actual_requested_name_without_overwriting_peer_records() {
    let (out, root) = ready_fixture("reserved-launch-name");
    assert!(out.status.success(), "{out:?}");
    let name = fs::read_to_string(root.path().join("requested-name")).unwrap();
    let name = name.trim();
    let records = root.path().join(".local/state/routing/launch/sessions");
    let saved = |name| {
        serde_json::from_slice::<serde_json::Value>(&fs::read(records.join(name)).unwrap()).unwrap()
    };
    assert_eq!(
        saved("build-0001.json")["session_id"],
        "22222222-2222-2222-2222-222222222222"
    );
    assert_eq!(saved("build-0003.json")["session_id"], "saved");
    assert_ne!(name, "build-0002");
    assert_eq!(
        saved(&format!("{name}.json"))["session_id"],
        "33333333-3333-3333-3333-333333333333"
    );
}

#[test]
fn ready_rediscovers_a_transcript_created_by_the_final_roster_read() {
    assert_refused("late-new-transcript");
}

#[test]
fn ready_rediscovers_a_job_link_changed_by_the_final_roster_read() {
    assert_refused("late-link");
}

#[test]
fn ready_refuses_a_missing_state_file_for_a_named_job() {
    assert_refused("missing-job-state");
}

#[test]
fn ready_rechecks_a_peer_that_disappears_while_its_process_is_live() {
    assert_refused("late-vanished");
}

#[test]
fn ready_refuses_an_id_seen_only_by_the_parent() {
    let (_, root) = assert_rejected_successor("parent-baseline");
    assert!(root.path().join("parent-saw").exists());
}

#[test]
fn ready_uses_verified_prompt_aliases_even_when_originals_are_missing() {
    assert_confirmed_successor("missing-original-handoff");
    assert_confirmed_successor("missing-original-card");
}

#[test]
fn ready_refuses_a_stop_requested_during_child_setup() {
    assert_refused("late-stop");
}

#[test]
fn ready_refuses_a_remote_target_even_without_a_local_peer() {
    assert_refused("remote-alone");
}

/// A fresh same-checkout bare role cannot stand in for the reserved numbered name.
#[test]
fn ready_does_not_adopt_a_bare_role_without_an_acknowledgement() {
    assert_rejected_successor("identity-bare-role");
}

/// An acknowledged job can still start even when every roster sample is empty of successors.
#[test]
fn ready_does_not_retry_an_acknowledged_job_of_unknown_state() {
    for case in [
        "identity-queued-job",
        "identity-queued-job-error",
        "identity-queued-job-cr",
    ] {
        let (out, root) = ready_fixture(case);
        let launches = fs::read_to_string(root.path().join("launched")).unwrap();
        assert_eq!(launches.matches("--bg").count(), 1, "{out:?}");
        assert!(!root.path().join("stopped").exists(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("acknowledged job may still be running, no retry"),
            "{out:?}"
        );
    }
}

/// Once the parent verifies a live peer, the child's missing row alone cannot clear it.
#[test]
fn ready_refuses_a_peer_missing_from_every_child_sample() {
    assert_refused("parent-vanished");
}

/// A roster title must not hide activity linked from the numbered launch record.
#[test]
fn ready_checks_a_saved_job_when_the_roster_decorates_the_name() {
    assert_refused("decorated-saved-job");
}

/// The returned peer row is otherwise eligible, so the identity guard must name it.
#[test]
fn ready_rejects_a_successor_id_that_belongs_to_an_admitted_peer() {
    assert_pre_existing("baseline-successor", "22222222");
}

/// An unrelated session is still part of the identity baseline.
#[test]
fn ready_rejects_a_successor_id_that_belongs_to_an_unrelated_session() {
    assert_pre_existing("unrelated-successor", "44444444");
}

/// Assert the identity diagnostic as well as no publication or stop.
fn assert_pre_existing(case: &str, id: &str) {
    let (out, _) = assert_rejected_successor(case);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(
        error.contains(&format!("launcher returned pre-existing session {id}")),
        "{out:?}"
    );
}

/// Reservation-only and first-child-only observations survive until confirmation.
#[test]
fn ready_refuses_ids_observed_only_during_reservation_or_the_first_child() {
    for (case, sample) in [
        ("identity-reservation-observed", "reserved-saw"),
        ("identity-reservation-failed-setup", "reserved-saw"),
        ("identity-retry-observed", "first-child-saw"),
    ] {
        let (out, root) = assert_rejected_successor(case);
        assert!(root.path().join(sample).exists());
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("launcher returned pre-existing session 44444444"),
            "{out:?}"
        );
    }
}

/// Failed startup can be diagnosed without a fresh live roster row.
#[test]
fn ready_reports_startup_failure_without_a_listed_worker() {
    for case in ["identity-early-failure", "identity-failed-row"] {
        let (out, _) = assert_rejected_successor(case);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("fixture startup failed"),
            "{case}: {out:?}"
        );
    }
}

/// An acknowledged worker may take longer to show up than the unacknowledged lookup window.
#[test]
fn ready_accepts_an_acknowledged_worker_listed_after_the_old_identity_window() {
    assert_confirmed_successor("identity-late-listed");
}

/// The ready record retains the actual daemon job and the exact outgoing session.
#[test]
fn ready_records_the_verified_job_and_predecessor() {
    let (out, root) = ready_fixture("identity-distinct-job");
    assert!(out.status.success(), "{out:?}");
    let path = root.path().join(".local/state/routing/launch/build.json");
    let record: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(record["job_id"], "abcd1234");
    assert_eq!(
        record["predecessor_session_id"],
        "11111111-1111-1111-1111-111111111111"
    );
}

/// Several thousand prelaunch IDs fit in the binding file while the command line stays short.
#[test]
fn ready_passes_a_large_baseline_through_the_private_binding_file() {
    assert_confirmed_successor("large-binding");
}

/// The recovered prompt remains readable in the next handover using a different pair.
#[test]
fn ready_can_handover_twice_after_recovering_a_removed_prompt_source() {
    let (out, root) = ready_fixture("two-handoffs");
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("successor 44444444"),
        "{out:?}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("stopped")).unwrap(),
        "11111111\nabcd1234\n"
    );
}
