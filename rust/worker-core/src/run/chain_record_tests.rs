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

/// The controller reads both vote forms; one identity counts once whichever form arrives first.
#[test]
fn old_and_compact_votes_of_one_identity_count_once() {
    let state = tempfile::tempdir().unwrap();
    let roster = vec![Item {
        key: "fixture:ONE".into(),
        revision: "1".into(),
    }];
    let mut compact = compact_vote();
    compact.detail.summary.as_mut().unwrap().items_sha256 = VoteSummary::items_digest(&roster);
    let mut old = compact.clone();
    old.detail.summary = None;
    old.common.items = roster;
    let run = old.common.writer_run_id.clone();
    // The sender's current form reaches the controller on its own.
    write(state.path(), &old).unwrap();
    assert_eq!(read::<Vote>(state.path(), &run).unwrap(), Some(old.clone()));
    // The compact form of the same vote is the next attempt of the same record.
    compact.common.attempt = 2;
    write(state.path(), &compact).unwrap();
    assert_eq!(
        read::<Vote>(state.path(), &run).unwrap(),
        Some(compact.clone())
    );
    // An old-form retry after that is a further attempt, never a second record.
    old.common.attempt = 3;
    write(state.path(), &old).unwrap();
    assert_eq!(read::<Vote>(state.path(), &run).unwrap(), Some(old.clone()));
    // A different roster is a different identity in either form.
    old.common.attempt = 4;
    old.common.items = vec![Item {
        key: "fixture:TWO".into(),
        revision: "1".into(),
    }];
    assert!(write(state.path(), &old).is_err());
}

/// An ended run turns a compact waiting vote into one refusal and repeats without a new attempt.
/// An imported copy belongs to its owner; the ending of the run must leave it as fetched.
#[test]
fn ended_run_leaves_an_imported_waiting_vote_alone() {
    let state = tempfile::tempdir().unwrap();
    let mut vote = compact_vote();
    vote.common.state = "waiting".into();
    vote.common.reason = Some("review running".into());
    let run = vote.common.writer_run_id.clone();
    let wire = serde_json::to_value(&vote).unwrap();
    import(state.path(), &run, "worker-host", Vote::FILE, &wire, false).unwrap();
    refuse_waiting(state.path(), &run, "run ended before the review settled").unwrap();
    let path = directory(state.path(), &run).unwrap().join(Vote::FILE);
    let stored = record_file::read_json(&path).unwrap();
    assert_eq!(stored["state"], "waiting");
    assert_eq!(stored["attempt"], 1);
    assert_eq!(stored["fetched_from"], "worker-host");
}

/// A blank reason still refuses the vote with a valid reason instead of an invalid record.
#[test]
fn blank_refusal_reason_falls_back_to_a_fixed_text() {
    let state = tempfile::tempdir().unwrap();
    let mut vote = compact_vote();
    vote.common.state = "waiting".into();
    vote.common.reason = Some("review running".into());
    let run = vote.common.writer_run_id.clone();
    write(state.path(), &vote).unwrap();
    refuse_waiting(state.path(), &run, "  \n ").unwrap();
    let stored = read::<Vote>(state.path(), &run).unwrap().unwrap();
    assert_eq!(stored.common.state, "refused");
    assert!(stored
        .common
        .reason
        .as_deref()
        .is_some_and(|r| !r.trim().is_empty()));
}

#[test]
fn ended_run_refuses_a_waiting_compact_vote_once() {
    let state = tempfile::tempdir().unwrap();
    let mut vote = compact_vote();
    vote.common.state = "waiting".into();
    vote.common.reason = Some("review running".into());
    let run = vote.common.writer_run_id.clone();
    write(state.path(), &vote).unwrap();
    refuse_waiting(state.path(), &run, "run ended before the review settled").unwrap();
    let stored = read::<Vote>(state.path(), &run).unwrap().unwrap();
    assert_eq!(stored.common.state, "refused");
    assert_eq!(stored.common.attempt, 2);
    refuse_waiting(state.path(), &run, "run ended before the review settled").unwrap();
    let again = read::<Vote>(state.path(), &run).unwrap().unwrap();
    assert_eq!(again.common.attempt, 2);
}
