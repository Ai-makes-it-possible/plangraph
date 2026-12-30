//! File and decision-source observations for the shadow collector.
use super::*;

/// Run Git in the fixture with a local commit identity.
fn fixture_git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid");
    super::command(command, Instant::now() + std::time::Duration::from_secs(5)).unwrap()
}

/// A later quotation of an already delivered row adds no event.
#[test]
fn decision_feed_does_not_deliver_a_quoted_copy() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let go = "| D-2 | demo | GO routing demo:A |";
    fs::write(&log, format!("{go}\n")).unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "delivered GO"]);
    let delivered = git(&["rev-parse", "HEAD"]);
    // A separator ensures the diff identifies the second copy as the addition.
    fs::write(&log, format!("{go}\n\n~~~\n{go}\n~~~\n")).unwrap();
    git(&["commit", "-qam", "quote delivered GO"]);
    let tip = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &tip]);

    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, events, _) = decisions(&config, json!(delivered), None, deadline).unwrap();
    assert_eq!(cursor, tip);
    assert!(events.is_empty());
}

/// A malformed intermediate log cannot turn a second physical copy into another urgent GO.
#[test]
fn decision_feed_deduplicates_a_delimiter_only_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let row = "| D-2 | demo | GO routing demo:A |";
    let original = format!("{row}\n~~~\n{row}\n~~~\n");
    fs::write(&log, &original).unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "one visible GO"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(&log, original.strip_suffix("~~~\n").unwrap()).unwrap();
    git(&["commit", "-qam", "remove the closing delimiter"]);
    fs::write(&log, &original).unwrap();
    git(&["commit", "-qam", "restore the closing delimiter"]);
    let tip = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &tip]);
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, events, _) = decisions(&config, json!(base), None, deadline).unwrap();
    assert_eq!(cursor, tip);
    assert!(events.is_empty());
    assert!(decisions(&config, cursor, None, deadline)
        .unwrap()
        .1
        .is_empty());
}

/// Removing delimiters makes a previously quoted row visible without adding it again.
#[test]
fn decision_feed_delivers_a_row_when_fence_only_changes_make_it_visible() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let row = "| D-2 | demo | GO routing demo:A |";
    fs::write(&log, "decisions\n").unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "initial"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(&log, format!("~~~\n{row}\n~~~\n")).unwrap();
    git(&["commit", "-qam", "quote a decision"]);
    fs::write(&log, format!("{row}\n")).unwrap();
    git(&["commit", "-qam", "remove delimiters"]);
    let tip = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &tip]);

    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, events, _) = decisions(&config, json!(base), None, deadline).unwrap();
    assert_eq!(cursor, tip);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, json!({"commit":tip,"line":row}));
    assert!(decisions(&config, cursor, None, deadline)
        .unwrap()
        .1
        .is_empty());
}

#[test]
fn decision_feed_attributes_quoted_row_to_the_valid_visibility_change() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let row = "| D-2 | demo | GO routing demo:A |";
    fs::write(&log, format!("~~~\n{row}\n~~~\n")).unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "quoted"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(&log, format!("~~~\n{row}\n")).unwrap();
    git(&["commit", "-qam", "remove only the closer"]);
    let damaged = git(&["rev-parse", "HEAD"]);
    fs::write(&log, format!("{row}\n")).unwrap();
    git(&["commit", "-qam", "make the row visible"]);
    let tip = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &tip]);
    for bookmark in [&base, &damaged] {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let (cursor, events, _) = decisions(&config, json!(bookmark), None, deadline).unwrap();
        assert_eq!(cursor, tip);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, json!({"commit":tip,"line":row}));
    }
}

#[test]
fn decision_feed_drains_an_undecodable_historical_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, b"\xff\n").unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "invalid historical byte"]);
    let base = git(&["rev-parse", "HEAD"]);
    let row = "| D-2 | demo | GO routing demo:A |";
    let mut bytes = b"\xff\n".to_vec();
    bytes.extend_from_slice(format!("{row}\n").as_bytes());
    fs::write(&log, bytes).unwrap();
    git(&["commit", "-qam", "add a valid LF row"]);
    let added = git(&["rev-parse", "HEAD"]);
    fs::write(&log, format!("{row}\n")).unwrap();
    git(&["commit", "-qam", "remove the invalid byte"]);
    let tip = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &tip]);
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, events, _) = decisions(&config, json!(base), None, deadline).unwrap();
    assert_eq!(cursor, tip);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, json!({"commit":added,"line":row}));
    assert!(decisions(&config, json!(added), None, deadline)
        .unwrap()
        .1
        .is_empty());
}

/// A large page returns completed observations and resumes at the next commit.
#[test]
fn decision_feed_checkpoints_a_bounded_history_page() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let mut document = String::from("Decisions\n");
    fs::write(&log, &document).unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "initial"]);
    let base = git(&["rev-parse", "HEAD"]);
    let mut commits = Vec::new();
    for number in 1..=history::HISTORY_PAGE + 1 {
        use std::fmt::Write;
        writeln!(document, "| D-{number} | demo | GO routing demo:A |").unwrap();
        fs::write(&log, &document).unwrap();
        git(&["commit", "-qam", "append decision"]);
        commits.push(git(&["rev-parse", "HEAD"]));
    }
    let tip = commits.last().unwrap();
    git(&["update-ref", "refs/remotes/origin/main", tip]);
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, first, _) = decisions(&config, json!(base), None, deadline).unwrap();
    assert_eq!(cursor, commits[history::HISTORY_PAGE - 1]);
    let (cursor, rest, _) = decisions(&config, cursor, None, deadline).unwrap();
    assert_eq!(cursor, tip.as_str());
    assert_eq!(rest.len(), 1);
    let delivered: Vec<_> = first
        .iter()
        .chain(&rest)
        .map(|event| event.data["commit"].as_str().unwrap())
        .collect();
    assert_eq!(delivered, commits);
}

/// A commit without a decision blob does not block the later restore.
#[test]
fn decision_feed_resumes_after_log_is_deleted_and_restored() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "decisions\n").unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "initial"]);
    let base = git(&["rev-parse", "HEAD"]);

    fs::remove_file(&log).unwrap();
    git(&["commit", "-qam", "delete log"]);
    let go = "| D-1 | demo | GO routing demo:A |";
    fs::write(&log, format!("decisions\n{go}\n")).unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "restore log with GO"]);
    let tip = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &tip]);

    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, events, _) = decisions(&config, json!(base), None, deadline).unwrap();
    assert_eq!(cursor, tip);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, json!({"commit":tip,"line":go}));
}

/// A row removed before the scan is excluded even if another addition survives.
#[test]
fn decision_feed_skips_a_row_removed_before_the_scan() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "decisions\n").unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "initial"]);
    let base = git(&["rev-parse", "HEAD"]);

    let go = "| D-1 | demo | GO routing demo:A |";
    let other = "| D-2 | another-project | GO another-role |";
    fs::write(&log, format!("decisions\n{go}\n{other}\n")).unwrap();
    git(&["commit", "-qam", "add two rows"]);
    fs::write(&log, format!("decisions\n{other}\n")).unwrap();
    git(&["commit", "-qam", "remove mistaken GO"]);
    let tip = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &tip]);

    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, events, _) = decisions(&config, json!(base), None, deadline).unwrap();
    assert_eq!(cursor, tip);
    assert!(events.is_empty());
}

/// A repaired tip lets both sources drain the Git changes the tip still shows.
#[test]
fn decision_feed_drains_history_after_a_fence_repair() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args).trim().to_owned();
    git(&["init", "-qb", "main"]);
    let path = crate::land::finish_row::DECISIONS_LOG;
    let log = dir.path().join(path);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    // Keep the blob above the ordinary 8 MiB source cap while its patches are small.
    let preface = "x".repeat(CAP as usize);
    fs::write(&log, format!("{preface}\n")).unwrap();
    git(&["add", path]);
    git(&["commit", "-qm", "initial"]);
    config.decision_base = git(&["rev-parse", "HEAD"]);
    let go = "| D-2 | demo | GO routing demo:A |";
    let grant = "| D-3 | demo | grant routing demo:A |";
    let quoted = "| D-1 | demo | GO routing demo:A |";
    fs::write(&log, format!("{preface}\n~~~\n{quoted}\n{go}\n")).unwrap();
    git(&["commit", "-qam", "open fence"]);
    let broken = git(&["rev-parse", "HEAD"]);
    let tracking = "refs/remotes/origin/main";
    git(&["update-ref", tracking, &broken]);
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    assert_eq!(
        decisions(&config, Value::Null, None, deadline)
            .err()
            .as_deref(),
        Some("unclosed code fence in decision log at line 2")
    );

    fs::write(
        &log,
        format!("{preface}\n~~~\n{quoted}\n~~~\n{go}\n{grant}\n"),
    )
    .unwrap();
    git(&["commit", "-qam", "close fence"]);
    let repaired = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", tracking, &repaired]);
    let (cursor, events, _) = decisions(&config, Value::Null, None, deadline).unwrap();
    assert_eq!(cursor, repaired);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].data, json!({"commit":broken,"line":go}));
    assert_eq!(events[1].data, json!({"commit":repaired,"line":grant}));

    let read = |query: &str| match query {
        "?head=1" => Ok(json!({"import_commit":repaired,"switch_seq":12})),
        "?since=12" => Ok(json!({"seq":12,"rows":[]})),
        _ => panic!("unexpected projection {query}"),
    };
    let (cursor, drained, _) = ledger_decisions(&config, Value::Null, deadline, read).unwrap();
    assert_eq!(cursor, json!({"keeper":"keeper:12","git":repaired}));
    assert_eq!(drained.len(), events.len());
    for (drained, observed) in drained.iter().zip(events) {
        assert_eq!(drained.data, observed.data);
    }
}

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
/// A drained Keeper bookmark skips the protected rollback export and resumes later Git rows.
fn rollback_maps_keeper_bookmark_to_export_commit() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = super::super::fixture(dir.path());
    let git = |args: &[&str]| fixture_git(dir.path(), args);
    git(&["init", "-qb", "main"]);
    let remote = tempfile::tempdir().unwrap();
    git(&["init", "--bare", "-q", remote.path().to_str().unwrap()]);
    git(&["remote", "add", "origin", remote.path().to_str().unwrap()]);
    let log = dir.path().join("router/docs/decisions-log.md");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "decisions\n").unwrap();
    git(&["add", "router/docs/decisions-log.md"]);
    git(&["commit", "-qm", "initial"]);
    config.decision_base = git(&["rev-parse", "HEAD"]).trim().into();
    fs::write(
        &log,
        "decisions\n~~~\n| D-8 | GO routing demo:A |\n~~~\n| D-1 | GO routing demo:A |\n| D-2 | GO another-role |\n",
    )
    .unwrap();
    git(&["commit", "-qam", "two decisions"]);
    git(&["push", "-q", "origin", "main"]);
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let (cursor, events, _) = decisions(&config, Value::Null, None, deadline).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "go");
    assert!(events[0].urgent);
    assert!(events[0].data["line"].as_str().unwrap().contains("D-1"));
    assert!(decisions(&config, cursor.clone(), None, deadline)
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
    git(&["push", "-q", "origin", "main"]);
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
    let export = git(&["rev-parse", "HEAD"]).trim().to_owned();
    let mapping = |seq, commit| crate::site::config::DecisionRollback { seq, commit };
    let valid = mapping(16, export.clone());
    assert!(decisions(&config, keeper_cursor.clone(), Some(&valid), deadline).is_err());
    git(&["push", "-q", "origin", "main"]);
    for invalid in [
        None,
        Some(mapping(15, export.clone())),
        Some(mapping(16, "invalid".into())),
    ] {
        assert!(decisions(&config, keeper_cursor.clone(), invalid.as_ref(), deadline).is_err());
    }
    let (git_cursor, events, _) =
        decisions(&config, keeper_cursor.clone(), Some(&valid), deadline).unwrap();
    assert_eq!(git_cursor, export);
    assert!(events.is_empty());
    use std::io::Write;
    File::options()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(b"| D-6 | GO routing demo:A |\n")
        .unwrap();
    git(&["commit", "-qam", "after export"]);
    git(&["push", "-q", "origin", "main"]);
    let (git_cursor, events, _) =
        decisions(&config, keeper_cursor, Some(&valid), deadline).unwrap();
    assert_eq!(git_cursor, git(&["rev-parse", "HEAD"]).trim());
    assert_eq!(events.len(), 1);
    assert!(events[0].data["line"].as_str().unwrap().contains("D-6"));
    assert!(decisions(&config, git_cursor, Some(&valid), deadline)
        .unwrap()
        .1
        .is_empty());
}
