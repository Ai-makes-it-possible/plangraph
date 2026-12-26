use super::*;
use serde_json::json;

fn put(runs: &Path, name: &str, body: &str) {
    let dir = runs.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("record.json"), body).unwrap();
}

fn ids(found: &Scan) -> Vec<&str> {
    found
        .rows
        .iter()
        .filter_map(|row| row["run_id"].as_str())
        .collect()
}

fn look(runs: &Path, index: &mut Index, wanted: &Wanted) -> Scan {
    scan(runs, index, wanted, |_| true)
}

#[test]
fn an_ended_run_is_listed_only_when_something_asks_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let runs = dir.path();
    for (id, status, started) in [
        ("run-done", "completed", 1),
        ("run-failed", "failed", 2),
        ("run-live", "running", 3),
        ("run-limited", "limited", 4),
        ("run-input", "needs_input", 5),
        ("run-orphan", "orphaned", 6),
        ("run-new", "a_status_of_tomorrow", 7),
    ] {
        put(
            runs,
            id,
            &json!({"run_id":id,"status":status,"started":started}).to_string(),
        );
    }
    let mut index = Index::default();
    // The first look and the second, which knows the ended ones, list the same.
    for _ in 0..2 {
        let found = look(runs, &mut index, &Wanted::default());
        assert_eq!(
            ids(&found),
            [
                "run-new",
                "run-orphan",
                "run-input",
                "run-limited",
                "run-live"
            ]
        );
        assert_eq!(found.ids.len(), 7);
        assert_eq!(found.unreadable, None);
    }
    let wanted = Wanted {
        ids: BTreeSet::from(["run-done".into()]),
        ..Wanted::default()
    };
    assert!(ids(&look(runs, &mut index, &wanted)).contains(&"run-done"));
}

#[test]
fn a_run_named_by_its_status_file_brings_the_runs_it_handed_on_to() {
    let dir = tempfile::tempdir().unwrap();
    let runs = dir.path();
    put(
        runs,
        "run-a",
        r#"{"run_id":"run-a","status":"failed","card":{"writer_status_path":"/s"},"child_run_id":"run-b"}"#,
    );
    put(
        runs,
        "run-b",
        r#"{"run_id":"run-b","status":"failed","continuation_run_id":"run-c"}"#,
    );
    put(runs, "run-c", r#"{"run_id":"run-c","status":"completed"}"#);
    put(runs, "run-d", r#"{"run_id":"run-d","status":"completed"}"#);
    let wanted = Wanted {
        status_paths: BTreeSet::from(["/s".into()]),
        ..Wanted::default()
    };
    let mut index = Index::default();
    for _ in 0..2 {
        let found = look(runs, &mut index, &wanted);
        let mut listed = ids(&found);
        listed.sort_unstable();
        assert_eq!(listed, ["run-a", "run-b", "run-c"]);
    }
}

#[test]
fn a_record_that_is_replaced_rewritten_or_removed_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let runs = dir.path();
    let done = r#"{"run_id":"run-a","status":"failed"}"#;
    put(runs, "run-a", done);
    let mut index = Index::default();
    assert!(look(runs, &mut index, &Wanted::default()).rows.is_empty());
    let file = runs.join("run-a/record.json");
    let open = r#"{"run_id":"run-a","status":"queued"}"#;
    super::super::record_io::atomic_write_private(&file, open.as_bytes()).unwrap();
    assert_eq!(ids(&look(runs, &mut index, &Wanted::default())), ["run-a"]);
    put(runs, "run-a", done);
    assert!(look(runs, &mut index, &Wanted::default()).rows.is_empty());
    put(runs, "run-a", "{torn");
    let found = look(runs, &mut index, &Wanted::default());
    assert_eq!(
        found.unreadable.map(|bad| bad.to_string()),
        Some("run record run-a: invalid_json".into())
    );
    std::fs::remove_dir_all(runs.join("run-a")).unwrap();
    assert!(look(runs, &mut index, &Wanted::default()).ids.is_empty());
    assert!(index.entries.is_empty());
}

#[test]
fn a_record_the_caller_cannot_use_is_never_skipped() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "run-a",
        r#"{"run_id":"run-a","status":"failed"}"#,
    );
    let mut index = Index::default();
    for _ in 0..2 {
        let found = scan(dir.path(), &mut index, &Wanted::default(), |_| false);
        assert_eq!(ids(&found), ["run-a"]);
    }
}

#[test]
fn a_folder_outside_the_listing_is_checked_and_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "other",
        r#"{"run_id":"run-x","status":"running"}"#,
    );
    put(dir.path(), "torn", "{");
    let found = look(dir.path(), &mut Index::default(), &Wanted::default());
    assert!(found.rows.is_empty() && found.ids.is_empty());
    assert_eq!(found.unreadable.unwrap().run, "torn");
}

#[test]
fn the_completion_names_the_item_of_a_record_without_one() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "run-a",
        r#"{"run_id":"run-a","status":"running","completion":{"item":"plangraph:AAA-1"}}"#,
    );
    let found = look(dir.path(), &mut Index::default(), &Wanted::default());
    assert_eq!(found.rows[0]["item_key"], "plangraph:AAA-1");
}

#[test]
fn the_stored_index_is_written_only_when_it_learnt_something() {
    let dir = tempfile::tempdir().unwrap();
    let runs = dir.path().join("runs");
    let stored = dir.path().join("index.json");
    put(&runs, "run-a", r#"{"run_id":"run-a","status":"failed"}"#);
    let mut index = Index::load(&stored);
    look(&runs, &mut index, &Wanted::default());
    index.save(&stored).unwrap();
    let mut again = Index::load(&stored);
    assert_eq!(again.entries, index.entries);
    look(&runs, &mut again, &Wanted::default());
    assert!(!again.changed);
}
