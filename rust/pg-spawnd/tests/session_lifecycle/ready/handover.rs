use super::fixture::ready_fixture;
use std::fs;

#[test]
fn daemon_prompt_digest_uses_the_predecessor_without_client_environment() {
    // The isolated mock daemon invokes this same binary to run the actual digest.
    if std::env::var_os("FIXTURE_RUN_DIGEST").is_some() {
        let args = ["resume-digest", "--role", "build", "--tree", "."].map(str::to_owned);
        assert_eq!(plangraph_cli::site::cli(&args), Some(0));
        return;
    }
    let (out, root) = ready_fixture("digest-daemon");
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
    let command = fs::read_to_string(root.join("daemon-command")).unwrap();
    let after_stop = std::process::Command::new("/bin/sh")
        .env_clear()
        .env("HOME", root)
        .env("PATH", root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CEILING_DIRECTORIES", root.parent().unwrap())
        .current_dir(root)
        .args(["-c", command.trim()])
        .output()
        .unwrap();
    assert!(after_stop.status.success(), "{after_stop:?}");
    let final_page = String::from_utf8_lossy(&after_stop.stdout);
    assert!(
        final_page.contains("Predecessor stop verified."),
        "{final_page}"
    );
    assert!(
        final_page.contains("late order during predecessor shutdown"),
        "{final_page}"
    );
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
