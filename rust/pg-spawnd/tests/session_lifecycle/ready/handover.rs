use super::fixture::{digest::daemon_digest, ready_fixture};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

#[test]
fn daemon_prompt_digest_uses_the_predecessor_without_client_environment() {
    // The isolated mock daemon invokes this same binary to run the actual digest.
    if std::env::var_os("FIXTURE_RUN_DIGEST").is_some() {
        let args = ["resume-digest", "--role", "build", "--tree", "."].map(str::to_owned);
        assert_eq!(plangraph_cli::site::cli(&args), Some(0));
        return;
    }
    assert_daemon_digest("digest-daemon");
}

/// The bound command keeps the launcher transcript root under an existing daemon.
#[test]
fn daemon_prompt_digest_uses_the_launchers_custom_transcript_root() {
    assert_daemon_digest("digest-daemon-custom");
}

/// Verify the prompt before publication and after a prompt predecessor exit.
fn assert_daemon_digest(case: &str) {
    let (out, root) = ready_fixture(case);
    assert!(out.status.success(), "{out:?}");
    let root = root.path();
    let first = fs::read_to_string(root.join("daemon-digest")).unwrap();
    assert!(
        first.contains("queued for the verified predecessor"),
        "{first}"
    );
    assert!(!root.join("digest-already-published").exists());
    assert!(!root.join("digest-polled-agents").exists(), "{first}");
    assert!(root.join("daemon-worker-exited").is_file(), "{out:?}");
    assert!(
        first.contains("Preview") && !first.contains("late order during predecessor shutdown"),
        "{first}"
    );
    assert_final_digest(root);
}

/// The same startup command can verify a later exit without losing orders.
#[test]
fn daemon_digest_finishes_after_a_delayed_or_manually_closed_predecessor() {
    for case in ["digest-daemon-delayed", "digest-daemon-interactive"] {
        let (out, root) = ready_fixture(case);
        assert!(out.status.success(), "{case}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("successor 33333333"));
        let root = root.path();
        for page in ["daemon-digest", "daemon-still-live-digest"] {
            let preview = fs::read_to_string(root.join(page)).unwrap();
            assert!(preview.contains("Preview"), "{case}, {page}: {preview}");
        }
        if case == "digest-daemon-delayed" {
            let preview = fs::read_to_string(root.join("daemon-still-mapped-digest")).unwrap();
            assert!(preview.contains("Preview"), "{case}: {preview}");
        }
        assert_final_digest(root);
    }
}

/// The final reread includes the orders delivered through the predecessor's shutdown.
fn assert_final_digest(root: &Path) {
    let final_page = daemon_digest(root);
    assert!(
        final_page.contains("Predecessor stop verified."),
        "{final_page}"
    );
    assert!(
        final_page.contains("late order during predecessor shutdown"),
        "{final_page}"
    );
    assert!(
        final_page.contains("queued for the verified predecessor"),
        "{final_page}"
    );
    assert!(!final_page.contains("Preview"), "{final_page}");
    let spec = root.join(".local/state/routing/launch/build.json");
    let record: serde_json::Value = serde_json::from_slice(&fs::read(spec).unwrap()).unwrap();
    let card = Path::new(record["card"].as_str().unwrap());
    for name in [
        "digest.json",
        "digest.paths",
        "digest.exit",
        "digest.stopped",
    ] {
        let mode = fs::metadata(card.with_file_name(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}

#[test]
fn ready_waits_for_fresh_linked_answers_after_stale_or_replaced_transcripts() {
    for case in [
        "linked-stale-answer",
        "linked-wrong-session",
        "linked-old-same-session",
    ] {
        let (out, root) = ready_fixture(case);
        assert!(out.status.success(), "{case}: {out:?}");
        assert!(
            root.path().join("stopped-after-real").is_file(),
            "{case}: {out:?}"
        );
        assert!(!root
            .path()
            .join(".claude/projects/work/33333333-3333-3333-3333-333333333333.jsonl")
            .exists());
    }
}

#[test]
fn missing_ready_snapshots_fall_back_to_hash_matching_symlink_originals() {
    let (out, root) = ready_fixture("symlink-originals");
    assert!(out.status.success(), "{out:?}");
    assert!(root.path().join("stopped").is_file(), "{out:?}");
    let record: serde_json::Value = serde_json::from_slice(
        &fs::read(root.path().join(".local/state/routing/launch/build.json")).unwrap(),
    )
    .unwrap();
    let handoff = record["handoff"].as_str().unwrap();
    assert!(!fs::symlink_metadata(handoff).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(handoff).unwrap(), "checked");

    let (out, root) = ready_fixture("symlink-originals-changed");
    assert!(!out.status.success(), "{out:?}");
    assert!(!root.path().join("launched").exists(), "{out:?}");
    assert!(!root.path().join("stopped").exists(), "{out:?}");
}
