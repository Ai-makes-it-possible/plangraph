use super::*;

/// The ready pair and the live prompt backup stay private even with a zero umask.
#[test]
fn ready_keeps_temporary_directories_private_under_a_permissive_umask() {
    let (out, root) = ready_fixture("permissive-umask");
    assert!(out.status.success(), "{out:?}");
    assert_private_pair(root.path());
    assert_eq!(
        fs::read_to_string(root.path().join("backup-mode"))
            .unwrap()
            .trim(),
        "700"
    );
    let backup = fs::read_to_string(root.path().join("backup-directory")).unwrap();
    assert!(!root.path().join(backup.trim()).exists());
}

/// Losing the daemon mapping does not prove that the previously verified worker exited.
#[test]
fn ready_refuses_a_closing_row_whose_worker_mapping_disappears() {
    for case in ["closing-unmapped", "closing-remapped-fallback"] {
        let (out, root) = ready_fixture(case);
        assert!(
            root.path().join("worker-unmapped").exists(),
            "{case}: {out:?}"
        );
        assert!(!root.path().join("launched").exists(), "{case}: {out:?}");
        assert!(!root.path().join("stopped").exists(), "{case}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("live session 22222222"),
            "{case}: {out:?}"
        );
    }
}

/// A child launcher that disappears before reporting the daemon result cannot be retried.
#[test]
fn ready_withholds_retry_when_the_launcher_dies_after_admission() {
    let (out, root) = ready_fixture("lost-unlisted");
    let launches = fs::read_to_string(root.path().join("launched")).unwrap();
    assert_eq!(launches.matches("--bg").count(), 1, "{out:?}");
    assert!(!root.path().join("stopped").exists(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no retry"),
        "{out:?}"
    );
}

/// The outgoing session is kept if the verified successor cannot be recorded.
#[test]
fn ready_keeps_the_predecessor_when_promotion_fails() {
    for case in [
        "promotion-missing",
        "promotion-mismatch",
        "promotion-unwritable",
    ] {
        let (out, root) = ready_fixture(case);
        assert!(
            root.path().join("altered-pending").exists(),
            "{case}: {out:?}"
        );
        assert!(!root.path().join("stopped").exists(), "{case}: {out:?}");
        assert!(!out.status.success(), "{case}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("promotion"),
            "{case}: {out:?}"
        );
    }
}

/// API errors and synthetic assistant rows cannot confirm a guarded successor.
#[test]
fn ready_waits_for_a_real_assistant_turn() {
    let (out, root) = ready_fixture("assistant-answers-later");
    assert!(out.status.success(), "{out:?}");
    assert!(root.path().join("stopped-after-real").exists(), "{out:?}");
}

/// A no-start-time roster row needs separately verified fresh job evidence.
#[test]
fn ready_accepts_a_missing_roster_start_only_with_fresh_job_evidence() {
    assert_confirmed_successor("identity-job-start-fresh");
    for case in ["identity-job-start-missing", "identity-job-start-stale"] {
        assert_rejected_successor(case);
    }
}

#[test]
fn ready_accepts_a_null_roster_start_with_fresh_job_evidence() {
    assert_confirmed_successor("identity-job-start-null");
}

/// A UUID acknowledgement binds the roster job even when its start time is absent.
#[test]
fn ready_accepts_an_acknowledged_uuid_with_fresh_roster_job_evidence() {
    for case in ["identity-uuid-job-fresh", "identity-uuid-job-null"] {
        let (out, root) = ready_fixture(case);
        assert!(out.status.success(), "{case}: {out:?}");
        assert!(root.path().join("stopped").is_file(), "{case}: {out:?}");
        let saved = root.path().join(".local/state/routing/launch/build.json");
        let record: serde_json::Value = serde_json::from_slice(&fs::read(saved).unwrap()).unwrap();
        assert_eq!(record["job_id"], "abcd1234", "{case}: {out:?}");
    }
    for case in [
        "identity-uuid-job-missing",
        "identity-uuid-job-stale",
        "identity-uuid-job-other-session",
        "identity-uuid-job-other-checkout",
        "identity-uuid-job-unsafe",
    ] {
        assert_rejected_successor(case);
    }
}

#[test]
fn ready_supplies_the_verified_digest_pair_before_publishing_the_successor() {
    let (out, root) = ready_fixture("digest-at-spawn");
    assert!(out.status.success(), "{out:?}");
    assert!(!root.path().join("digest-already-published").exists());
    let binding: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join("digest-binding")).unwrap()).unwrap();
    assert_eq!(binding[0], "build");
    assert_eq!(binding[1], "11111111-1111-1111-1111-111111111111");
    let publish = root.path().join(".local/state/routing/launch/build.json");
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(publish).unwrap()).unwrap();
    assert_eq!(binding[2], saved["card"]);
    assert_eq!(binding[2], saved["predecessor_card"]);
    assert_eq!(
        fs::read(root.path().join("digest-card-at-spawn")).unwrap(),
        fs::read(binding[2].as_str().unwrap()).unwrap()
    );
}

#[test]
fn ready_confirms_the_verified_jobs_linked_assistant_turn() {
    let (out, root) = ready_fixture("linked-confirmation");
    assert!(out.status.success(), "{out:?}");
    assert!(!root.path().join("real-turn").exists(), "{out:?}");
    assert!(!root
        .path()
        .join(".claude/projects/work/33333333-3333-3333-3333-333333333333.jsonl")
        .exists());
}

#[test]
fn ready_retains_launch_identity_when_the_numbered_record_cannot_be_published() {
    let (out, root) = ready_fixture("numbered-record-collision");
    assert!(!out.status.success(), "{out:?}");
    assert!(!root.path().join("stopped").exists(), "{out:?}");
    let launch = root.path().join(".local/state/routing/launch");
    assert!(!launch.join("build.pending.json").exists());
    assert_eq!(
        fs::read_to_string(launch.join("sessions/build-0003.json"))
            .unwrap()
            .trim(),
        "reserved by a concurrent writer"
    );
    let runs = fs::read_dir(root.path().join("spawn-state/runs")).unwrap();
    assert!(
        runs.flatten().any(|entry| {
            let record: serde_json::Value =
                serde_json::from_slice(&fs::read(entry.path().join("record.json")).unwrap())
                    .unwrap();
            record["session_id"] == "33333333-3333-3333-3333-333333333333"
                && record["background_job_id"] == "abcd1234"
        }),
        "{out:?}"
    );
}

#[test]
fn ready_predecessor_survives_resuming_the_same_numbered_writer() {
    let (out, root) = ready_fixture("numbered-resume");
    assert!(out.status.success(), "{out:?}");
    let spec: serde_json::Value = serde_json::from_slice(
        &fs::read(
            root.path()
                .join(".local/state/routing/launch/sessions/writer-0003.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(spec["session_id"], "33333333-3333-3333-3333-333333333333");
    assert_eq!(
        spec["predecessor_session_id"],
        "11111111-1111-1111-1111-111111111111"
    );
    let ready: serde_json::Value = serde_json::from_slice(
        &fs::read(root.path().join(".local/state/routing/launch/build.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(spec["predecessor_card"], ready["card"]);
    assert_ne!(spec["predecessor_card"], spec["card"]);
    assert!(fs::read_to_string(root.path().join("launched"))
        .unwrap()
        .contains("--resume"));
}

/// The cutoff must not be advanced to the snapshot time when the original is gone.
#[test]
fn ready_marks_the_cutoff_unknown_when_only_the_snapshot_survives() {
    let (out, root) = ready_fixture("missing-original-card");
    assert!(out.status.success(), "{out:?}");
    let launch = root.path().join(".local/state/routing/launch/build.json");
    let spec: serde_json::Value = serde_json::from_slice(&fs::read(launch).unwrap()).unwrap();
    let saved = fs::metadata(spec["card"].as_str().unwrap()).unwrap();
    assert_eq!(saved.modified().unwrap(), std::time::UNIX_EPOCH);
}

/// A later ordinary respawn must still use the private handoff saved by ready.
#[test]
fn ready_saved_pair_survives_an_ordinary_respawn() {
    let (out, root) = ready_fixture("ordinary-respawn");
    assert!(out.status.success(), "{out:?}");
    let launches = fs::read_to_string(root.path().join("launched")).unwrap();
    assert_eq!(launches.matches("--bg").count(), 2, "{out:?}");
    let original = fs::read_to_string(root.path().join("first-handoff")).unwrap();
    let launch = root.path().join(".local/state/routing/launch/build.json");
    let spec: serde_json::Value = serde_json::from_slice(&fs::read(launch).unwrap()).unwrap();
    assert_eq!(spec["handoff"], original);
}
