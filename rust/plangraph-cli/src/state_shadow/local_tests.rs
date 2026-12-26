//! File and decision-source observations for the shadow collector.
use super::*;

#[test]
fn a_stale_quota_file_fails_the_source_and_a_fresh_one_reads() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    fs::write(&config.quota, "{}").unwrap();
    assert!(quota(&config, Value::Null).is_ok());
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    File::options()
        .write(true)
        .open(&config.quota)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(
        quota(&config, Value::Null).err().as_deref(),
        Some("quota status is stale")
    );
}

#[test]
fn observes_scoped_go_from_data_commits_without_a_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = super::super::fixture(dir.path());
    let git = |args: &[&str]| {
        let mut command = Command::new("git");
        command
            .current_dir(dir.path())
            .args(args)
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid");
        super::command(command, Instant::now() + std::time::Duration::from_secs(5)).unwrap()
    };
    git(&["init", "-q"]);
    let log = dir.path().join("router/docs/decisions-log.md");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "decisions\n").unwrap();
    git(&["add", "router/docs/decisions-log.md"]);
    git(&["commit", "-qm", "initial"]);
    config.decision_base = git(&["rev-parse", "HEAD"]).trim().into();
    fs::write(
        &log,
        "decisions\n| D-1 | GO routing demo:A |\n| D-2 | GO another-role |\n",
    )
    .unwrap();
    git(&["commit", "-qam", "two decisions"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, events, _) = decisions(&config, Value::Null, deadline).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "go");
    assert!(events[0].urgent);
    assert!(events[0].data["line"].as_str().unwrap().contains("D-1"));
    assert!(decisions(&config, cursor.clone(), deadline)
        .unwrap()
        .1
        .is_empty());

    let import = cursor.as_str().unwrap();
    let position = |query: &str| match query {
        "?head=1" => Ok(json!({"import_commit":import,"switch_seq":12,"withheld":3})),
        "?since=12" => Ok(json!({"seq":15,"withheld":2,"rows":[
            {"seq":14,"line":"| D-3 | demo | grant routing demo:A |"}
        ]})),
        "?since=15" => Ok(json!({"seq":16,"withheld":1,"rows":[]})),
        _ => panic!("unexpected projection {query}"),
    };
    let (keeper_cursor, events, _) =
        ledger_decisions(&config, Value::Null, deadline, position).unwrap();
    assert_eq!(keeper_cursor, json!({"keeper":"keeper:15","git":import}));
    assert_eq!(
        events
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        ["go", "grant"]
    );
    git(&["commit", "--allow-empty", "-qm", "unrelated after import"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let later_git_cursor = git(&["rev-parse", "HEAD"]);
    let (late_switch, late_events, _) =
        ledger_decisions(&config, json!(later_git_cursor.trim()), deadline, position).unwrap();
    assert_eq!(late_switch, keeper_cursor);
    assert_eq!(late_events.len(), 1);
    assert_eq!(late_events[0].kind, "grant");
    let (keeper_cursor, events, _) =
        ledger_decisions(&config, keeper_cursor, deadline, position).unwrap();
    assert_eq!(keeper_cursor["keeper"], "keeper:16");
    assert!(events.is_empty());

    fs::write(&log, "decisions\n| D-5 | grant routing demo:A |\n| D-1 | GO routing demo:A |\n| D-2 | GO another-role |\n").unwrap();
    git(&["commit", "-qam", "export from Keeper"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let (git_cursor, events, _) = decisions(&config, keeper_cursor, deadline).unwrap();
    assert_eq!(git_cursor, git(&["rev-parse", "HEAD"]).trim());
    assert_eq!(events.len(), 1);
    assert!(events[0].data["line"].as_str().unwrap().contains("D-5"));
}
