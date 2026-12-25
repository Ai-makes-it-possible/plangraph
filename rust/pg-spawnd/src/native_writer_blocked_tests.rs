//! Native writer admission and blocked reply checks.
use super::{sandbox_tests::fixture_host, *};
use std::time::Duration;

/// Check that a real feeder card passes native admission and reaches the Codex arguments.
#[cfg(unix)]
#[test]
fn native_writer_reader_accepts_the_feeder_card_effort() {
    use plangraph_cli::feeder::{card, Policy, Task};
    for (tier, expected) in [("standard", "medium"), ("high", "high")] {
        let item: Task =
            serde_json::from_value(json!({"key":"demo:ROUTE","review_tier":tier})).unwrap();
        let card = card(&item, ".", "reviews", &Policy::default());
        check_launch_card(&card).unwrap();
        let args = model_args(&writer_effort(&card).unwrap());
        assert_eq!(card["model"], args[1]);
        assert_eq!(args[3], format!("model_reasoning_effort={expected}"));
    }
}

/// The actual Host must verify both types of dirt and reject an unbound status artifact.
#[test]
fn blocked_reply_checks_real_checkout_and_artifact_binding() {
    let dir = tempfile::tempdir().unwrap();
    let (mut host, _, worktree) = fixture_host(&dir);
    let tracked = worktree.join("tracked.txt");
    fs::write(&tracked, "base").unwrap();
    for args in [&["add", "tracked.txt"][..], &["commit", "-qm", "tracked"]] {
        assert!(pg_worker_core::git_test_support::command(&worktree)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let base = host.head().unwrap();
    fs::create_dir(&host.reviews).unwrap();
    let root = host.reviews.canonicalize().unwrap();
    let artifact = root.join("status.txt");
    let now = std::time::SystemTime::now();
    let timestamp = |time| chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339();
    let record = json!({"run_id":host.run_id,"item_key":"demo:A","session_id":"session",
        "push_ref":"refs/heads/lane/feeder-fixture","review_dir":root,"writer_status_path":artifact,
        "writer_turns":[{"started":timestamp(now),"ended":timestamp(now + Duration::from_secs(1))}]});
    let reply = json!({"schema_version":1,"result":"BLOCKED","run_id":host.run_id,
        "base_sha":base,"head_sha":base,"items":[{"item_key":"demo:A",
        "owner":"fixture-owner","input_id":"owner-data"}]});
    let save = |reply: &Value, modified| {
        fs::write(&artifact, reply.to_string()).unwrap();
        fs::File::options()
            .write(true)
            .open(&artifact)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
    };
    let accepted = |host: &mut Host| {
        native_writer::blocked::reply(host, &record, "session", &base, &base)
            .unwrap()
            .is_some()
    };
    let fresh = now + Duration::from_millis(500);
    save(&reply, fresh);
    assert!(accepted(&mut host));
    fs::write(&tracked, "modified").unwrap();
    assert!(!accepted(&mut host));
    fs::write(&tracked, "base").unwrap();
    let untracked = worktree.join("new.txt");
    fs::write(&untracked, "source").unwrap();
    assert!(!accepted(&mut host));
    fs::remove_file(&untracked).unwrap();
    assert!(accepted(&mut host));

    save(&reply, now - Duration::from_secs(2));
    assert!(!accepted(&mut host));
    for (field, value) in [
        ("run_id", json!("run-other")),
        ("unknown_field", json!(true)),
        (
            "items",
            json!([{"item_key":"demo:OTHER","owner":"fixture-owner","input_id":"owner-data"}]),
        ),
    ] {
        let mut invalid = reply.clone();
        invalid[field] = value;
        save(&invalid, fresh);
        assert!(!accepted(&mut host), "{invalid}");
    }
    save(&reply, fresh);
    host.cwd = dir.path().join("missing-worktree");
    assert!(native_writer::blocked::reply(&mut host, &record, "session", &base, &base).is_err());
}
