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

/// Construct a receipt using the admission producer's field names and types.
fn admission() -> Receipt<Admission> {
    serde_json::from_value(serde_json::json!({
        "schema":1, "attempt":1, "batch_id":"pick-fixture", "writer_run_id":"run-fixture",
        "repository":"example/sample", "items":[{"key":"sample:BUILD","revision":"r1"}],
        "time":"2026-12-26T10:00:00Z", "state":"admitted",
        "claimant":"fixture-writer", "epochs":{"sample:BUILD":1}, "computer":"fixture-node",
        "branch":"refs/heads/batch/fixture", "base_commit":"1".repeat(40)
    }))
    .unwrap()
}

/// Missing fields, unknown schemas and a non-ready state without a reason fail closed.
#[test]
fn chain_rejects_unreadable_receipts() {
    let state = tempfile::tempdir().unwrap();
    let dir = directory(state.path(), "run-fixture").unwrap();
    fs::create_dir_all(&dir).unwrap();
    let canonical = serde_json::to_value(admission()).unwrap();
    let path = dir.join(Admission::FILE);
    for field in ["schema", "items", "time", "epochs", "attempt"] {
        let mut value = canonical.clone();
        value.as_object_mut().unwrap().remove(field);
        fs::write(&path, value.to_string()).unwrap();
        assert!(
            read::<Admission>(state.path(), "run-fixture").is_err(),
            "{field}"
        );
    }
    for (field, replacement) in [
        ("schema", serde_json::json!(2)),
        ("state", serde_json::json!("waiting")),
    ] {
        let mut value = canonical.clone();
        value[field] = replacement;
        fs::write(&path, value.to_string()).unwrap();
        assert!(
            read::<Admission>(state.path(), "run-fixture").is_err(),
            "{field}"
        );
    }
}

/// A replay preserves the same receipt and changes must use the next attempt.
#[test]
fn chain_replay_is_a_noop_and_replacement_needs_the_next_attempt() {
    let state = tempfile::tempdir().unwrap();
    let folder = state.path();
    let initial = admission();
    write(folder, &initial).unwrap();
    let path = directory(folder, "run-fixture")
        .unwrap()
        .join(Admission::FILE);
    let time = fs::metadata(path).unwrap().modified().unwrap();
    write(folder, &initial).unwrap();
    assert_eq!(
        fs::metadata(
            directory(folder, "run-fixture")
                .unwrap()
                .join(Admission::FILE)
        )
        .unwrap()
        .modified()
        .unwrap(),
        time
    );
    let mut next = initial.clone();
    next.detail.computer = "fixture-other".into();
    assert!(write(folder, &next).is_err());
    assert_eq!(read(folder, "run-fixture").unwrap(), Some(initial));
    next.common.attempt = 2;
    write(folder, &next).unwrap();
    assert_eq!(read(folder, "run-fixture").unwrap(), Some(next));
}

/// A chain read or publication cannot follow a linked receipt or chain directory.
#[cfg(unix)]
#[test]
fn chain_rejects_linked_files_and_directories() {
    use std::os::unix::fs::symlink;
    let state = tempfile::tempdir().unwrap();
    let dir = directory(state.path(), "run-fixture").unwrap();
    let other = state.path().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    let record = admission();
    let target = other.join(Admission::FILE);
    fs::write(&target, serde_json::to_vec(&record).unwrap()).unwrap();
    symlink(&other, &dir).unwrap();
    assert!(read::<Admission>(state.path(), "run-fixture").is_err());
    assert!(write(state.path(), &record).is_err());
    fs::remove_file(&dir).unwrap();
    fs::create_dir(&dir).unwrap();
    symlink(target, dir.join(Admission::FILE)).unwrap();
    assert!(read::<Admission>(state.path(), "run-fixture").is_err());
    assert!(write(state.path(), &record).is_err());

    let run_dir = dir.parent().unwrap();
    let relocated = state.path().join("relocated");
    fs::remove_file(dir.join(Admission::FILE)).unwrap();
    fs::write(
        dir.join(Admission::FILE),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    fs::rename(run_dir, &relocated).unwrap();
    symlink(relocated, run_dir).unwrap();
    assert!(read::<Admission>(state.path(), "run-fixture").is_err());
}

/// Only a copy imported from the named writer may prove its admission.
#[test]
fn a_mirror_needs_the_authenticated_writer_and_cannot_supply_controller_outcome() {
    let state = tempfile::tempdir().unwrap();
    let record = admission();
    let value = serde_json::to_value(&record).unwrap();
    let run = "run-fixture";
    import(
        state.path(),
        run,
        "fixture-node",
        Admission::FILE,
        &value,
        false,
    )
    .unwrap();
    assert_eq!(
        read_fetched(state.path(), run, "fixture-node").unwrap(),
        Some(record)
    );
    assert!(read_fetched::<Admission>(state.path(), run, "fixture-other").is_err());

    let mut outcome = value;
    outcome["state"] = serde_json::json!("done");
    outcome["missing_goals"] = serde_json::json!([]);
    outcome["proofs"] = serde_json::json!({});
    assert!(import(
        state.path(),
        run,
        "fixture-node",
        Outcome::FILE,
        &outcome,
        false
    )
    .is_err());
}
