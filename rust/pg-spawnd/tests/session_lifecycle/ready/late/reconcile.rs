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
