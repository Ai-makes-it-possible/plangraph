use std::{fs, os::unix::fs::PermissionsExt};

#[path = "ready/fixture.rs"]
mod fixture;
#[path = "ready/late.rs"]
mod late;
use fixture::ready_fixture;

/// An older live idle peer can remain running after a verified local successor starts.
#[test]
fn ready_leaves_the_older_idle_peer_running() {
    let (out, root) = ready_fixture("idle");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("successor 33333333"), "{out:?}");
    assert!(stdout.contains("left idle session 22222222"), "{out:?}");
    let stopped = fs::read_to_string(root.path().join("stopped")).unwrap();
    assert_eq!(stopped, "11111111\n");
}

/// A refusal reports the blocker and leaves both sessions untouched.
fn assert_refused(case: &str) {
    let (why, starts) = match case {
        "changed-card" | "changed-handoff" | "mixed-pair" | "bad-card-alone" => {
            ("ready pair changed", 0)
        }
        "before-blocker" => ("live session 33333333", 0),
        "late-stop" => ("role deliberately stopped", 0),
        "remote-alone" => ("ready launch target is no longer local", 0),
        "interactive-roster-unreadable" => ("daemon roster unreadable", 0),
        "retry-busy" | "retry-child-busy" | "lost-child" => ("live session 22222222", 1),
        _ => ("live session 22222222", 0),
    };
    let (out, root) = ready_fixture(case);
    let output = [out.stdout, out.stderr].concat();
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains(why), "{output}");
    let launches = fs::read_to_string(root.path().join("launched")).unwrap_or_default();
    assert_eq!(launches.matches("--bg").count(), starts);
    assert!(!root.path().join("stopped").exists());
    assert!(!root.path().join("ssh-called").exists());
    assert!(!output.contains("left idle session"), "{output}");
    if case == "retry-busy" {
        let prompt = fs::read_to_string(
            root.path()
                .join(".local/state/routing/launch/build.restart.md"),
        )
        .unwrap();
        assert!(prompt.lines().any(|line| line == "checked"), "{prompt}");
    }
}

macro_rules! ready_refusals {
    ($($test:ident: $case:literal,)*) => {$(
        #[test]
        fn $test() {
            assert_refused($case);
        }
    )*};
}
ready_refusals! {
    ready_refuses_the_named_committed_legacy_owner: "legacy-committed-owner",
    ready_refuses_the_named_pending_legacy_owner: "legacy-pending-owner",
    ready_refuses_an_admitted_peer_whose_liveness_becomes_unknown: "child-unknown",
    ready_refuses_a_linked_transcript_found_by_session_id: "linked-by-session",
    ready_refuses_a_linked_transcript_found_by_saved_session: "linked-by-saved-session",
    ready_refuses_a_linked_transcript_found_by_daemon_worker: "linked-by-daemon",
    ready_refuses_missing_daemon_evidence_for_a_live_interactive_peer: "interactive-roster-unreadable",
    ready_refuses_a_corrupt_associated_job: "corrupt-related-job",
    ready_rechecks_activity_at_the_child_boundary: "late-activity",
    ready_refuses_a_peer_whose_row_turns_working_at_launch: "late-row",
    ready_retains_the_child_sample_when_the_launcher_disappears: "lost-child",
    ready_refuses_a_newer_peer: "newer",
    ready_refuses_a_working_peer: "working",
    ready_refuses_an_attended_peer: "attended",
    ready_refuses_unknown_peer_age: "unknown-age",
    ready_refuses_an_unreadable_transcript: "unreadable-transcript",
    ready_refuses_an_unreadable_lease: "unreadable-lease",
    ready_refuses_a_malformed_lease: "bad-lease",
    ready_requires_a_verified_card: "bad-card",
    ready_keeps_the_remote_role_refusal: "remote",
    ready_rechecks_the_peer_before_launch: "before-busy",
    ready_refuses_a_changed_card: "changed-card",
    ready_refuses_a_changed_handoff: "changed-handoff",
    ready_rechecks_the_peer_before_retry: "retry-busy",
    ready_refuses_an_older_recorded_owner: "recorded-owner",
    ready_rechecks_the_peer_at_child_launch: "child-busy",
    ready_rechecks_a_renamed_peer_admitted_by_the_child_before_retry: "retry-child-busy",
    ready_refuses_a_recent_job_transcript: "linked-busy",
    ready_refuses_to_mix_snapshots_and_originals: "mixed-pair",
    ready_refuses_an_invalid_pair_without_peers: "bad-card-alone",
    ready_reports_no_waiver_when_another_peer_blocks: "before-blocker",
    ready_refuses_the_committed_owner_beside_a_pending_record: "pending-owner",
    ready_refuses_a_live_pending_owner_even_if_the_committed_record_wins: "stale-pending-owner",
    ready_refuses_a_counter_peer_without_a_start_time: "missing-start",
    ready_refuses_an_old_counter_started_after_ready: "after-marker",
}

#[test]
fn ready_accepts_a_stale_background_row_when_no_daemon_runs() {
    let (out, root) = ready_fixture("daemon-gone");
    assert!(out.status.success(), "{out:?}");
    assert!(root.path().join("launched").exists());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("left idle session"));
}

#[test]
fn ready_removes_copies_after_ordinary_prelaunch_failures() {
    for (case, why) in [
        ("missing-mcp", "mcp config"),
        ("policy-refused", "refused by policy"),
    ] {
        let (out, root) = ready_fixture(case);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(why),
            "{out:?}"
        );
        assert!(!root.path().join("launched").exists(), "{out:?}");
        assert_no_ready_copies(root.path());
    }
}

#[test]
fn ready_resolves_prompt_aliases_at_the_open_file() {
    for (case, expected) in [
        ("aliased-card", "# build card ·"),
        ("retargeted-prompt", "checked"),
    ] {
        let (out, root) = ready_fixture(case);
        assert!(out.status.success(), "{out:?}");
        let launch = fs::read_to_string(root.path().join("launched")).unwrap();
        assert!(launch.contains(expected), "{launch}");
        assert!(!launch.contains("replacement"), "{launch}");
    }
}

#[test]
fn ready_preserves_the_cards_original_cutoff() {
    let (out, root) = ready_fixture("card-mtime");
    assert!(out.status.success(), "{out:?}");
    let spec: serde_json::Value = serde_json::from_slice(
        &fs::read(root.path().join(".local/state/routing/launch/build.json")).unwrap(),
    )
    .unwrap();
    let time = |path| fs::metadata(path).unwrap().modified().unwrap();
    assert_eq!(
        time(root.path().join("handoff.card.md")),
        time(spec["card"].as_str().unwrap().into())
    );
}

#[test]
fn ready_rejects_a_successor_id_that_belongs_to_an_admitted_peer() {
    assert_rejected_successor("baseline-successor");
}

#[test]
fn ready_rejects_a_successor_id_that_belongs_to_an_unrelated_session() {
    assert_rejected_successor("unrelated-successor");
}

fn assert_rejected_successor(case: &str) -> (std::process::Output, tempfile::TempDir) {
    let (out, root) = ready_fixture(case);
    let launch = root.path().join(".local/state/routing/launch");
    assert!(root.path().join("launched").exists(), "{out:?}");
    assert!(!root.path().join("stopped").exists(), "{out:?}");
    assert!(!launch.join("build.pending.json").exists(), "{out:?}");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(launch.join("build.json")).unwrap()).unwrap();
    assert_eq!(record["session_id"], "11111111-1111-1111-1111-111111111111");
    assert!(!out.status.success(), "{out:?}");
    (out, root)
}

#[test]
fn ready_confirms_the_job_acknowledgement_instead_of_a_diagnostic_id() {
    assert_confirmed_successor("bound-ack");
}

#[test]
fn ready_accepts_a_labeled_successor_uuid() {
    assert_confirmed_successor("labeled-successor");
}

#[test]
fn ready_accepts_a_unique_fresh_roster_successor_without_a_job_acknowledgement() {
    assert_confirmed_successor("roster-successor");
    assert_confirmed_successor("identity-diagnostic");
}

#[test]
fn ready_looks_past_stale_state_for_the_acknowledged_job() {
    assert_confirmed_successor("stale-job-state");
    assert_confirmed_successor("stale-job-failure");
}

fn write_stale_job(
    root: &std::path::Path,
    unrelated: &str,
    case: &str,
    modified: std::time::SystemTime,
) {
    let job = root.join(".claude/jobs/33333333");
    fs::create_dir_all(&job).unwrap();
    let file = fs::File::create(job.join("state.json")).unwrap();
    let state = if case == "stale-job-failure" {
        "failed"
    } else {
        "working"
    };
    let record = serde_json::json!({"sessionId":unrelated,"cwd":root.join("other"),"state":state});
    serde_json::to_writer(&file, &record).unwrap();
    file.set_modified(modified).unwrap();
}

#[test]
fn ready_refuses_stale_and_prelaunch_roster_matches() {
    for case in ["identity-stale", "identity-baseline"] {
        assert_rejected_successor(case);
    }
}

#[test]
fn ready_refuses_ambiguous_roster_and_mixed_output_ids() {
    for case in ["identity-ambiguous", "identity-mixed", "identity-mixed-job"] {
        assert_rejected_successor(case);
    }
}

#[test]
fn ready_refuses_acknowledgements_with_a_mismatched_job_or_checkout() {
    for case in ["identity-wrong-job", "identity-other-checkout"] {
        assert_rejected_successor(case);
    }
}

#[test]
fn ready_continues_to_refuse_a_current_startup_failure() {
    let (out, root) = assert_rejected_successor("identity-current-failure");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("fixture startup failed"),
        "{out:?}"
    );
    assert!(root
        .path()
        .join(".claude/jobs/33333333/state.json")
        .exists());
}

fn assert_confirmed_successor(case: &str) {
    let (out, root) = ready_fixture(case);
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("successor 33333333"),
        "{out:?}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("stopped")).unwrap(),
        "11111111\n"
    );
}

#[test]
fn ready_ignores_a_corrupt_unrelated_job() {
    let (out, root) = ready_fixture("corrupt-unrelated-job");
    assert!(out.status.success(), "{out:?}");
    assert!(root.path().join("launched").exists(), "{out:?}");
}

#[test]
fn ready_removes_pair_copies_when_claude_cannot_be_spawned() {
    let (out, root) = ready_fixture("spawn-unavailable");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("launch executable unavailable"),
        "{out:?}"
    );
    assert!(!root.path().join("launched").exists(), "{out:?}");
    assert_no_ready_copies(root.path());
    let previous = root
        .path()
        .join(".local/state/routing/launch/build.restart.md");
    assert_eq!(
        fs::read_to_string(previous).unwrap(),
        "previous restart prompt\n"
    );
}

#[test]
fn ready_creates_private_pair_copies() {
    let (out, root) = ready_fixture("stable-pair");
    assert!(out.status.success(), "{out:?}");
    let spec: serde_json::Value = serde_json::from_slice(
        &fs::read(root.path().join(".local/state/routing/launch/build.json")).unwrap(),
    )
    .unwrap();
    let handoff = std::path::Path::new(spec["handoff"].as_str().unwrap());
    let card = std::path::Path::new(spec["card"].as_str().unwrap());
    let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(handoff.parent().unwrap()), 0o700);
    assert_eq!(mode(handoff), 0o600);
    assert_eq!(mode(card), 0o600);
}

#[test]
fn ready_refuses_before_launch_when_prompt_cannot_be_published() {
    let (out, root) = ready_fixture("blocked-prompt");
    let output = [out.stdout, out.stderr].concat();
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("restart record unwritable"), "{output}");
    assert!(!root.path().join("launched").exists(), "{output}");
    assert!(!root.path().join("stopped").exists(), "{output}");
    assert_no_ready_copies(root.path());
}

#[test]
fn ready_refuses_unresolved_background_liveness_at_launch() {
    assert_refused("unreadable-daemon");
}

#[test]
fn ready_refuses_forwarding_when_the_target_moves_after_admission() {
    let (out, root) = ready_fixture("moved-target");
    let output = [out.stdout, out.stderr].concat();
    let output = String::from_utf8_lossy(&output);
    assert!(
        output.contains("ready launch target is no longer local"),
        "{output}"
    );
    assert!(!root.path().join("moved.json").exists());
    for path in ["launched", "stopped", "ssh-called"] {
        assert!(!root.path().join(path).exists(), "{path}: {output}");
    }
    assert_no_ready_copies(root.path());
}

#[test]
fn ready_removes_copies_after_an_explicit_child_refusal() {
    let (_, root) = ready_fixture("child-busy");
    assert!(!root.path().join("launched").exists());
    assert_no_ready_copies(root.path());
}

fn assert_no_ready_copies(root: &std::path::Path) {
    let entries = fs::read_dir(root.join(".local/state/routing/launch")).unwrap();
    assert!(entries
        .map(Result::unwrap)
        .all(|entry| !entry.file_name().to_string_lossy().starts_with("ready-")));
}

#[test]
fn ready_uses_checked_handoff_bytes_when_the_saved_prompt_aliases_it() {
    let (out, root) = ready_fixture("aliased-prompt");
    assert!(out.status.success(), "{out:?}");
    let launch = fs::read_to_string(root.path().join("launched")).unwrap();
    assert!(!launch.contains("replacement"), "{launch}");
    assert!(launch.lines().any(|line| line == "checked"), "{launch}");
}

/// The record keeps the checked pair even when the ready source is overwritten during launch.
#[test]
fn ready_successor_keeps_stable_copies() {
    let (out, root) = ready_fixture("stable-pair");
    assert!(out.status.success(), "{out:?}");
    let path = root.path().join(".local/state/routing/launch/build.json");
    let spec: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let handoff = fs::read_to_string(spec["handoff"].as_str().unwrap()).unwrap();
    let card = fs::read_to_string(spec["card"].as_str().unwrap()).unwrap();
    assert_eq!(handoff, "checked");
    assert_eq!(card, "# build card · build-0002 · 2026-01-01T00:00Z\n");
    assert_eq!(
        std::path::Path::new(spec["handoff"].as_str().unwrap()).with_extension("card.md"),
        std::path::Path::new(spec["card"].as_str().unwrap())
    );
}

/// The child admission sample supplies the baseline for an unsuccessful first launch.
#[test]
fn ready_uses_the_admitted_peer_as_the_retry_baseline() {
    assert_ready_retry("retry-baseline");
}

#[test]
fn ready_retry_keeps_peers_from_both_admission_samples() {
    assert_ready_retry("retry-union");
}

fn assert_ready_retry(case: &str) {
    let (out, root) = ready_fixture(case);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("successor 33333333"), "{stdout}");
    assert_eq!(
        stdout.matches("left idle session 22222222").count(),
        1,
        "{stdout}"
    );
    let launches = fs::read_to_string(root.path().join("launched")).unwrap();
    assert_eq!(launches.matches("--bg").count(), 2);
}
