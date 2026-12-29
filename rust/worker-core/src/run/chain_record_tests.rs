use super::*;

/// A compact refused vote fixture with no seat data.
fn compact_vote() -> Receipt<Vote> {
    serde_json::from_value(serde_json::json!({
        "schema":1,"batch_id":"fixture","writer_run_id":"run-fixture",
        "repository":"fixture/repo","items":[],"time":"2026-12-26T14:00:00Z",
        "attempt":1,"state":"refused","reason":"fixture","head":"1".repeat(40),
        "basis":{"head":"1".repeat(40),"base":"4".repeat(40),"observed_main":"4".repeat(40),
            "diff_base":"4".repeat(40)},"seats":[],"waiting":[],"summary":{"items_sha256":"2".repeat(64),
        "writer_families":[],"reader_families":{},"review_sha256":"3".repeat(64),
        "review_run_id":"run-review"}
    }))
    .unwrap()
}

/// An accepted vote needs an exact basis and both parts of its review reference.
#[test]
fn compact_acceptance_requires_exact_basis_and_paired_reference() {
    let mut vote = compact_vote();
    vote.common.state = "accepted".into();
    let run = vote.common.writer_run_id.clone();
    assert!(validate(&vote, &run).is_ok());
    for basis in [
        serde_json::json!({}),
        serde_json::json!({"head":"5".repeat(40)}),
    ] {
        let mut invalid = vote.clone();
        invalid.detail.basis = basis;
        assert!(validate(&invalid, &run).is_err());
    }
    vote.common.state = "refused".into();
    vote.detail.summary.as_mut().unwrap().review_sha256 = None;
    assert!(validate(&vote, &run).is_err());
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

/// The compact vote survives an unavailable journal and an identical pass repairs its notification.
#[test]
fn compact_vote_replays_notification_after_rename() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let vote = compact_vote();
    let run = &vote.common.writer_run_id;
    let run_dir = record::run_dir(state, run).unwrap();
    let path = run_dir.join("chain/vote.json");
    let journal = state.join("run-lifecycle");
    let cursor = || super::super::lifecycle::page(state, 1).unwrap()["next_cursor"].clone();
    let row = serde_json::json!({"run_id":run,"status":"running"});
    super::super::lifecycle::publish(state, &run_dir.join("record.json"), &row).unwrap();
    let lock = crate::lockfile::try_lock(&journal.join("lock"))
        .unwrap()
        .unwrap();
    assert_eq!(
        write(state, &vote).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    let bytes = fs::read(&path).unwrap();
    assert_eq!(read::<Vote>(state, run).unwrap(), Some(vote.clone()));
    drop(lock);
    assert_eq!(cursor(), 1);
    write(state, &vote).unwrap();
    assert_eq!(fs::read(path).unwrap(), bytes);
    assert_eq!(cursor(), 2);
}

/// Checked publication can replay a failed notification without another replacement.
#[cfg(unix)]
#[test]
fn checked_vote_replays_notification_without_replacing_the_vote() {
    use super::super::lifecycle;
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    let vote = compact_vote();
    let run = &vote.common.writer_run_id;
    let dir = record::run_dir(state, run).unwrap();
    let row = serde_json::json!({"run_id":run,"status":"running"});
    lifecycle::publish(state, &dir.join("record.json"), &row).unwrap();
    let next = state.join("run-lifecycle/2.json");
    assert!(write_vote_checked(state, &vote, |_| fs::create_dir(&next)).is_err());
    let path = dir.join("chain/vote.json");
    let initial = fs::metadata(&path).unwrap().ino();
    assert_eq!(read::<Vote>(state, run).unwrap(), Some(vote.clone()));
    fs::remove_dir(&next).unwrap();
    assert_eq!(lifecycle::page(state, 1).unwrap()["next_cursor"], 1);
    write_vote_checked(state, &vote, |_| Ok(())).unwrap();
    assert_eq!(fs::metadata(path).unwrap().ino(), initial);
    assert_eq!(lifecycle::page(state, 1).unwrap()["next_cursor"], 2);
}

/// A run-bound receipt must account for every recorded epoch with a launch-owned key.
#[test]
fn run_bound_admission_requires_launch_claims_for_all_epochs() {
    let state = tempfile::tempdir().unwrap();
    let run = "run-fixture";
    let dir = directory(state.path(), run).unwrap();
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(Admission::FILE);
    let mut row = serde_json::json!({
        "schema": SCHEMA,
        "batch_id": "pick-fixture",
        "writer_run_id": run,
        "repository": "fixture/repo",
        "items": [{"key": "fixture:ONE", "revision": "r1"}],
        "time": "2026-12-26T14:00:00Z",
        "attempt": 1,
        "state": "admitted",
        "claimant": "fixture-principal",
        "epochs": {"fixture:ONE": 7},
        "launch_claimed": ["fixture:ONE"],
        "run_bound": true,
        "computer": "fixture-worker",
        "branch": "refs/heads/lane/fixture",
        "base_commit": "1".repeat(40),
    });
    fs::write(&path, row.to_string()).unwrap();
    assert!(read::<Admission>(state.path(), run).unwrap().is_some());

    for keys in [serde_json::json!([]), Value::Null] {
        row["launch_claimed"] = keys;
        fs::write(&path, row.to_string()).unwrap();
        let error = read::<Admission>(state.path(), run).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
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
        run_bound: false,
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
