use super::*;

#[test]
fn a_rewritten_role_config_moves_the_collector_to_the_new_session() {
    let dir = tempfile::tempdir().unwrap();
    let old = fixture(dir.path());
    let path = dir.path().join("routing.json");
    let write = |session: &str, transcript: &std::path::Path| {
        let mut doc = json!({
            "role":"routing", "principal":"routing-reader", "directory":dir.path(),
            "inbox":dir.path().join("inbox"), "transcript":transcript, "session_id":session,
            "data_repo":dir.path(), "decision_base":"a".repeat(40),
            "github_repo":"example/demo", "github_since":"2026-01-01T00:00:00Z",
            "quota":dir.path().join("quota.json"), "item_keys":["demo:A"],
            "lease_margin_seconds":600
        });
        doc["principal"] = json!("other-principal-after-start");
        std::fs::write(&path, doc.to_string()).unwrap();
    };
    let state = dir.path().join("state");
    write("session", &dir.path().join("session.jsonl"));
    assert!(follow_session(&old, &path, dir.path(), &state).is_none());
    let moved = dir.path().join(".claude/projects/-elsewhere");
    std::fs::create_dir_all(&moved).unwrap();
    std::fs::write(moved.join("next-2.jsonl"), "").unwrap();
    write("next-2", &dir.path().join("gone/next-2.jsonl"));
    let followed = follow_session(&old, &path, dir.path(), &state).unwrap();
    assert_eq!(followed.session_id, "next-2");
    assert_eq!(followed.transcript, moved.join("next-2.jsonl"));
    assert_eq!(
        followed.principal, "routing-reader",
        "authorization is not re-read"
    );
    write("../bad", &dir.path().join("x/../bad.jsonl"));
    assert!(follow_session(&old, &path, dir.path(), &state).is_none());
}

#[test]
fn a_replacement_adopted_later_reaches_the_collector_through_the_launch_record() {
    let dir = tempfile::tempdir().unwrap();
    let old = fixture(dir.path());
    let path = dir.path().join("routing.json");
    // The role file still names the old session: the launcher could not resolve the new one.
    let mut doc = json!({
        "role":"routing", "principal":"routing-reader", "directory":dir.path(),
        "inbox":dir.path().join("inbox"), "transcript":dir.path().join("session.jsonl"),
        "session_id":"session", "data_repo":dir.path(), "decision_base":"a".repeat(40),
        "github_repo":"example/demo", "github_since":"2026-01-01T00:00:00Z",
        "quota":dir.path().join("quota.json")
    });
    doc["item_keys"] = json!(["demo:A"]);
    std::fs::write(&path, doc.to_string()).unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(state.join("launch")).unwrap();
    let record = state.join("launch/routing.json");
    std::fs::write(&record, r#"{"session_id":null,"cwd":"/work/b"}"#).unwrap();
    assert!(follow_session(&old, &path, dir.path(), &state).is_none());
    // The watchdog adopts the replacement and commits it to the launch record.
    std::fs::write(&record, r#"{"session_id":"adopted-3","cwd":"/work/b"}"#).unwrap();
    let followed = follow_session(&old, &path, dir.path(), &state).unwrap();
    assert_eq!(followed.session_id, "adopted-3");
    let adopted = dir.path().join(".claude/projects/-work-b/adopted-3.jsonl");
    assert_eq!(followed.transcript, adopted);
    // The role file on disk carries both fields, so a restarted collector reads them too.
    let disk: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(disk["session_id"], "adopted-3");
    assert_eq!(disk["transcript"], json!(adopted));
    assert_eq!(disk["principal"], "routing-reader");
}

/// Commit the rollback cursor and resume a fresh scan from disk without replaying the export.
#[test]
fn rollback_bookmark_survives_restart() {
    use crate::site::config::Keeper;
    use pg_worker_core::git_test_support::command;
    use std::{fs, path::Path};

    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("data");
    fs::create_dir(&repo).unwrap();
    let config = Arc::new(fixture(&repo));
    let directory = root.path().join("journal");
    fs::create_dir(&directory).unwrap();
    let git = |path: &Path, args: &[&str]| {
        let out = command(path).args(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(root.path(), &["init", "-q", "--bare", "origin.git"]);
    git(&repo, &["init", "-qb", "main"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    let log_path = crate::land::finish_row::DECISIONS_LOG;
    let log = repo.join(log_path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let export_row = "| D-1 | GO routing demo:A |\n";
    fs::write(&log, export_row).unwrap();
    git(&repo, &["add", log_path]);
    git(&repo, &["commit", "-qm", "rollback export"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let export = git(&repo, &["rev-parse", "HEAD"]);
    let site = root.path().join("site.toml");
    let token = root.path().join("token");
    fs::write(&token, "fixture").unwrap();
    let client = Arc::new(
        crate::keeper_events::Client::new(&Env::from([
            ("PG_URL".into(), "http://127.0.0.1:0".into()),
            ("PG_TOKEN_FILE".into(), token.display().to_string()),
        ]))
        .unwrap(),
    );

    let bookmark = json!({"keeper":"keeper:16","git":"a".repeat(40)});
    let mut state = Checkpoint::default();
    state.bookmarks.insert(
        "decisions".into(),
        Bookmark {
            cursor: bookmark.clone(),
            failures: 0,
        },
    );
    journal::commit(&directory, 0, &mut state, &[]).unwrap();
    let scan_once = |decisions: Keeper| {
        // Run the real decision source; other observations are irrelevant to this handoff.
        let mut pending = SourceReads::new();
        for &source in SOURCES.iter().filter(|&&source| source != "decisions") {
            let (tx, rx) = mpsc::channel();
            tx.send(Ok((Value::Null, Vec::new(), false))).unwrap();
            pending.insert(source, rx);
        }
        let mut loaded = journal::load(&directory).unwrap();
        scan(
            &config,
            &client,
            &mut loaded,
            &directory,
            &mut pending,
            &Ok(decisions),
        )
        .unwrap();
        journal::load(&directory).unwrap()
    };
    let invalid = scan_once(Keeper::default());
    assert_eq!(invalid.bookmarks["decisions"].cursor, bookmark);
    assert_eq!(invalid.bookmarks["decisions"].failures, 1);
    fs::write(&site, format!("[keeper]\ndecision_source = \"log\"\n[keeper.decision_rollback]\nseq = 16\ncommit = \"{export}\"\n")).unwrap();
    let settings = crate::site::config::SiteConfig::load_from(&site)
        .unwrap()
        .keeper;
    let before = scan_once(settings.clone());
    assert_eq!(before.bookmarks["decisions"].cursor, export);
    assert_eq!(before.bookmarks["decisions"].failures, 0);
    assert_eq!(before.bytes, 0);

    fs::write(&log, format!("{export_row}| D-2 | GO routing demo:A |\n")).unwrap();
    git(&repo, &["commit", "-qam", "new decision"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let after = scan_once(settings.clone());
    assert_eq!(
        after.bookmarks["decisions"].cursor,
        git(&repo, &["rev-parse", "HEAD"])
    );
    assert_eq!(after.bookmarks["decisions"].failures, 0);
    let events = fs::read_to_string(directory.join("events.jsonl")).unwrap();
    assert_eq!(events.lines().count(), 1);
    assert!(events.contains("D-2"));
    assert_eq!(scan_once(settings).bytes, after.bytes);
}
