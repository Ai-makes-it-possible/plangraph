use super::*;

/// The first install attempt must match the controller's selected run and ordered items.
#[test]
fn checked_install_rejects_a_different_identity_on_the_first_attempt() {
    let state = tempfile::tempdir().unwrap();
    let queue: Receipt<LandingQueue> = serde_json::from_value(serde_json::json!({
        "schema":1,"batch_id":"fixture","writer_run_id":"run-watch","repository":"fixture/repo",
        "items":[{"key":"fixture:ONE","revision":"r1"}],"time":"2026-12-26T14:00:00Z",
        "attempt":1,"state":"merged","number":1,"reviewed_head":"a".repeat(40),
        "merge_run_id":"run-merge","merge_commit":"b".repeat(40),
        "merge_time":"2026-12-26T14:00:00Z","since":"2026-12-26T14:00:00Z",
    }))
    .unwrap();
    write(state.path(), &queue).unwrap();
    let mut value = serde_json::to_value(&queue).unwrap();
    value["state"] = "installed".into();
    value["entries"] = serde_json::json!([]);
    let valid: Receipt<Install> = serde_json::from_value(value).unwrap();
    let mut wrong_batch = valid.clone();
    wrong_batch.common.batch_id = "other".into();
    let mut wrong_repo = valid.clone();
    wrong_repo.common.repository = "fixture/other".into();
    let mut wrong_revision = valid.clone();
    wrong_revision.common.items[0].revision = "r2".into();
    for invalid in [wrong_batch, wrong_repo, wrong_revision] {
        assert!(write_install_checked(state.path(), &invalid, Some(&queue)).is_err());
        assert!(read::<Install>(state.path(), "run-watch")
            .unwrap()
            .is_none());
    }
    write_install_checked(state.path(), &valid, Some(&queue)).unwrap();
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
