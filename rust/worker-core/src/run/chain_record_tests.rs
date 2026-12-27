use super::*;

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

/// A b1b vote keeps its wire format and crosses the owner transport without review credit.
#[test]
fn a_legacy_chain_vote_keeps_its_receipt_format() {
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    let value = serde_json::json!({
        "schema":1,"batch_id":"fixture","writer_run_id":"run-fixture",
        "repository":"fixture/repo","items":[{"key":"fixture:ONE","revision":"r1"}],
        "time":"2026-12-26T14:00:00Z","attempt":1,"state":"accepted",
        "head":head,"basis":{"head":head,"base":base},"waiting":[],
        "seats":[{"computer":"fixture","run_id":"run-seat","served_family":"anthropic",
            "from":base,"through":head,"verdict":"ACCEPT","high":0,"med":0,"low":0,
            "guarded_paths":""}]
    });
    let receipt: Receipt<Vote> = serde_json::from_value(value.clone()).unwrap();
    write(source.path(), &receipt).unwrap();
    let files = owned(source.path(), "run-fixture", false);
    assert_eq!(files[Vote::FILE], value);
    import(
        target.path(),
        "run-fixture",
        "fixture",
        Vote::FILE,
        &value,
        false,
    )
    .unwrap();
    assert_eq!(
        read_bound::<Vote>(target.path(), "run-fixture", Some("fixture"))
            .unwrap()
            .unwrap(),
        receipt
    );
    let writer = serde_json::json!({"run_id":"run-fixture","role":"implement",
        "host":"fixture","origin_receipt":true,"final_head":head});
    assert!(review_vote(target.path(), &writer).unwrap().is_none());
}

#[test]
fn an_old_vote_without_witnesses_is_readable_and_replaceable() {
    let state = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    let value = serde_json::json!({
        "schema":1,"batch_id":"fixture","writer_run_id":"run-fixture",
        "repository":"fixture/repo","items":[{"key":"fixture:ONE","revision":"r1"}],
        "time":"2026-12-26T14:00:00Z","attempt":1,"state":"accepted",
        "head":head,"basis":{"head":head,"base":base},"waiting":[],"writer_families":["openai"],
        "seats":[{"computer":"fixture","run_id":"run-seat","served_family":"anthropic",
            "served_model":"claude-sonnet-5-6","from":base,"through":head,"verdict":"ACCEPT",
            "high":0,"med":0,"low":0,"guarded_paths":""}]
    });
    let path = directory(state.path(), "run-fixture")
        .unwrap()
        .join(Vote::FILE);
    record_io::atomic_write_private(&path, value.to_string().as_bytes()).unwrap();
    let mut receipt = read_bound::<Vote>(state.path(), "run-fixture", None)
        .unwrap()
        .unwrap();
    assert!(receipt
        .detail
        .counting_witness(&receipt.detail.seats[0], true)
        .is_none());
    let writer = serde_json::json!({"run_id":"run-fixture","role":"implement","final_head":head});
    assert!(review_vote(state.path(), &writer).unwrap().is_none());
    receipt.common.attempt += 1;
    receipt
        .detail
        .witnesses
        .insert("run-seat".into(), Witness::Witnessed);
    write(state.path(), &receipt).unwrap();
}
