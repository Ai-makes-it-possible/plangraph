use super::*;

/// A compact refused vote fixture with no seat data.
fn compact_vote() -> Receipt<Vote> {
    serde_json::from_value(serde_json::json!({
        "schema":1,"batch_id":"fixture","writer_run_id":"run-fixture",
        "repository":"fixture/repo","items":[],"time":"2026-12-26T14:00:00Z",
        "attempt":1,"state":"refused","reason":"fixture","head":"1".repeat(40),
        "basis":{},"seats":[],"waiting":[],"summary":{"items_sha256":"2".repeat(64),
        "writer_families":[],"reader_families":{},"review_sha256":"3".repeat(64),
        "review_run_id":"run-review"}
    }))
    .unwrap()
}

/// A 4 KiB wire payload round-trips after the controller adds provenance.
#[test]
fn compact_vote_wire_limit_excludes_import_provenance() {
    let worker = tempfile::tempdir().unwrap();
    let controller = tempfile::tempdir().unwrap();
    let mut vote = compact_vote();
    vote.common.reason = Some(String::new());
    vote.common.reason = Some("x".repeat(4096 - serde_json::to_vec(&vote).unwrap().len()));
    let run = &vote.common.writer_run_id;
    write(worker.path(), &vote).unwrap();
    let wire = owned(worker.path(), run, false).remove(Vote::FILE).unwrap();
    assert_eq!(serde_json::to_vec(&wire).unwrap().len(), 4096);
    let dest = controller.path();
    import(dest, run, "fixture-worker", Vote::FILE, &wire, false).unwrap();
    assert_eq!(read::<Vote>(controller.path(), run).unwrap(), Some(vote));
}

/// The pre-rename check can refuse with both locks held, and an interrupted notification replays.
#[test]
fn compact_vote_checks_staged_bytes_and_recovers_notification() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let vote = compact_vote();
    let run = &vote.common.writer_run_id;
    let run_dir = record::run_dir(state, run).unwrap();
    let path = run_dir.join("chain/vote.json");
    let journal = state.join("run-lifecycle");
    let entry = journal.join("2.json");
    let cursor = || super::super::lifecycle::page(state, 1).unwrap()["next_cursor"].clone();
    let row = serde_json::json!({"run_id":run,"status":"running"});
    super::super::lifecycle::publish(state, &run_dir.join("record.json"), &row).unwrap();
    for stale in [true, false] {
        assert!(write_vote_checked(state, &vote, || {
            if !record_io::synced(&path) {
                return Ok(());
            }
            let lock = crate::lockfile::try_lock(&journal.join("lock")).unwrap();
            assert!(lock.is_none());
            if stale {
                Err(io::ErrorKind::InvalidData.into())
            } else {
                fs::create_dir(&entry)
            }
        })
        .is_err());
        assert_eq!(path.exists(), !stale);
    }
    assert_eq!(read::<Vote>(state, run).unwrap(), Some(vote.clone()));
    fs::remove_dir(&entry).unwrap();
    assert_eq!(cursor(), 1);
    write_vote_checked(state, &vote, || Ok(())).unwrap();
    assert_eq!(cursor(), 2);
}

#[test]
/// Duplicate publication preserves one atomic receipt, while stale and invalid writes fail closed.
fn admission_attempts_bind_the_same_run_and_ordered_items() {
    let state = tempfile::tempdir().unwrap();
    let lifecycle = state.path().join("run-lifecycle");
    let record = state.path().join("runs/run-fixture/record.json");
    super::super::lifecycle::publish(
        state.path(),
        &record,
        &serde_json::json!({"run_id":"run-fixture", "status":"running"}),
    )
    .unwrap();
    let common = Common {
        schema: SCHEMA,
        batch_id: "pick-fixture".into(),
        writer_run_id: "run-fixture".into(),
        repository: "fixture/repo".into(),
        items: vec![Item {
            key: "fixture:ONE".into(),
            revision: "r1".into(),
        }],
        time: "2026-12-26T14:00:00Z".parse().unwrap(),
        attempt: 1,
        state: "admitted".into(),
        reason: None,
    };
    let detail = Admission {
        launch_claimed: Default::default(),
        implicit_launch: None,
        claimant: "fixture-principal".into(),
        epochs: BTreeMap::from([("fixture:ONE".into(), 7)]),
        computer: "fixture-worker".into(),
        branch: "refs/heads/lane/fixture".into(),
        base_commit: "1".repeat(40),
        reserved_head: None,
    };
    let mut receipt = Receipt { common, detail };
    fs::write(lifecycle.join("published"), b"unreadable").unwrap();
    assert!(write(state.path(), &receipt).is_err());
    assert_eq!(
        read::<Admission>(state.path(), "run-fixture")
            .unwrap()
            .unwrap(),
        receipt
    );
    fs::write(lifecycle.join("published"), b"1").unwrap();
    write(state.path(), &receipt).unwrap();
    write(state.path(), &receipt).unwrap();
    assert_eq!(
        super::super::lifecycle::page(state.path(), 1).unwrap()["next_cursor"],
        2
    );
    assert_eq!(
        read::<Admission>(state.path(), "run-fixture")
            .unwrap()
            .unwrap(),
        receipt
    );
    receipt.detail.epochs.insert("fixture:ONE".into(), 8);
    assert!(write(state.path(), &receipt).is_err());
    receipt.common.attempt = 2;
    write(state.path(), &receipt).unwrap();
    let path = directory(state.path(), "run-fixture")
        .unwrap()
        .join(Admission::FILE);
    for (field, value) in [("schema", serde_json::json!(2)), ("items", Value::Null)] {
        let mut broken = serde_json::to_value(&receipt).unwrap();
        broken[field] = value;
        fs::write(&path, serde_json::to_vec(&broken).unwrap()).unwrap();
        assert!(read::<Admission>(state.path(), "run-fixture").is_err());
    }
}
