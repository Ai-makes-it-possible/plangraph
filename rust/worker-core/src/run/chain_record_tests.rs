use super::*;

#[test]
/// Duplicate publication preserves one atomic receipt, while stale and invalid writes fail closed.
fn admission_attempts_bind_the_same_run_and_ordered_items() {
    let state = tempfile::tempdir().unwrap();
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
        claimant: "fixture-principal".into(),
        epochs: BTreeMap::from([("fixture:ONE".into(), 7)]),
        computer: "fixture-worker".into(),
        branch: "refs/heads/lane/fixture".into(),
        base_commit: "1".repeat(40),
        reserved_head: None,
    };
    let mut receipt = Receipt { common, detail };
    write(state.path(), &receipt).unwrap();
    write(state.path(), &receipt).unwrap();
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

#[test]
/// The original install and outcome payloads remain readable through lifecycle transport.
fn chain_record_legacy_payloads_round_trip_through_the_owner() {
    let state = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    let run = "run-legacy";
    let common = Common {
        schema: SCHEMA,
        batch_id: run.into(),
        writer_run_id: run.into(),
        repository: "fixture/repo".into(),
        items: vec![Item {
            key: "fixture:ONE".into(),
            revision: "r1".into(),
        }],
        time: "2026-12-26T14:00:00Z".parse().unwrap(),
        attempt: 1,
        state: "installed".into(),
        reason: None,
    };
    let install = Receipt {
        common: common.clone(),
        detail: Install {
            entries: vec![Activation {
                computer: "node-a".into(),
                contains_merge_commit: true,
                activation: "fixture".into(),
                revision: "r1".into(),
                acceptance_digest: "fixture-digest".into(),
                answers: BTreeMap::from([("Healthy".into(), GoalAnswer::Passed)]),
                watch_start: common.time,
                watch_end: common.time,
                watch: None,
            }],
        },
    };
    let outcome = Receipt {
        common: Common {
            state: "done".into(),
            ..common
        },
        detail: Outcome {
            missing_goals: Vec::new(),
            proofs: BTreeMap::from([(
                "Healthy".into(),
                Proof {
                    line: "Check passed".into(),
                    reference: "install.json".into(),
                },
            )]),
            entries: Vec::new(),
        },
    };
    write(state.path(), &install).unwrap();
    write(state.path(), &outcome).unwrap();

    let owned_install = &owned(state.path(), run, false)[Install::FILE];
    assert!(owned_install["entries"][0].get("watch").is_none());
    import(
        remote.path(),
        run,
        "node-a",
        Install::FILE,
        owned_install,
        false,
    )
    .unwrap();
    assert_eq!(
        read_installs(remote.path(), run)
            .unwrap()
            .get("node-a", None),
        Some(&install)
    );
    assert!(owned(remote.path(), run, false).is_empty());

    let owned_outcome = &owned(state.path(), run, true)[Outcome::FILE];
    assert!(owned_outcome.get("entries").is_none());
    import(
        remote.path(),
        run,
        "controller",
        Outcome::FILE,
        owned_outcome,
        true,
    )
    .unwrap();
    assert_eq!(read(remote.path(), run).unwrap(), Some(outcome));
}

#[test]
/// Full commits are allowed in proof references only in their two typed forms.
fn chain_record_outcome_checks_commit_proof_references() {
    let common = Common {
        schema: SCHEMA,
        batch_id: "batch".into(),
        writer_run_id: "run-writer".into(),
        repository: "fixture/repo".into(),
        time: "2026-12-26T16:00:00Z".parse().unwrap(),
        state: "done".into(),
        reason: None,
        attempt: 1,
        items: vec![Item {
            key: "fixture:CASE".into(),
            revision: "r1".into(),
        }],
    };
    let commit = "a".repeat(40);
    let mut outcome = Outcome {
        missing_goals: Vec::new(),
        proofs: BTreeMap::new(),
        entries: vec![OutcomeEntry {
            key: "fixture:CASE".into(),
            state: "done".into(),
            missing_goals: Vec::new(),
            proofs: BTreeMap::from([(
                "Merged".into(),
                Proof {
                    line: "merged on main".into(),
                    reference: format!("landing-queue.json {commit}"),
                },
            )]),
        }],
    };
    assert!(outcome.valid(&common));
    for bad in [
        format!("landing-queue.json {commit}aa"),
        format!("install.json {commit}"),
        format!("landing-queue.json {commit} extra"),
    ] {
        outcome.entries[0]
            .proofs
            .get_mut("Merged")
            .unwrap()
            .reference = bad;
        assert!(!outcome.valid(&common));
    }
}

/// An identical retry announces a receipt saved before the journal became writable.
#[test]
fn identical_receipt_reannounces_after_interruption() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let run = "run-fixture";
    let path = state.join("runs/run-fixture/record.json");
    let row = serde_json::json!({"run_id":run,"status":"running"});
    super::super::lifecycle::publish(state, &path, &row).unwrap();
    let receipt = Receipt {
        common: Common {
            schema: SCHEMA,
            batch_id: run.into(),
            writer_run_id: run.into(),
            repository: "fixture/repo".into(),
            items: vec![Item {
                key: "fixture:ONE".into(),
                revision: "r1".into(),
            }],
            time: "2026-12-26T14:00:00Z".parse().unwrap(),
            attempt: 1,
            state: "accepted".into(),
            reason: None,
        },
        detail: Vote {
            head: "a".repeat(40),
            basis: Value::Null,
            seats: vec![],
            waiting: vec![],
        },
    };
    // Stop at the durable receipt, before the notification.
    let writer = Writer::lock(state, run).unwrap();
    writer
        .publish::<Vote>(&serde_json::to_value(&receipt).unwrap())
        .unwrap();
    drop(writer);
    assert_eq!(
        super::super::lifecycle::page(state, 1).unwrap()["next_cursor"],
        1
    );
    write(state, &receipt).unwrap();
    let page = super::super::lifecycle::page(state, 1).unwrap();
    assert_eq!(page["next_cursor"], 2);
    assert!(page["rows"][0]["chain"][Vote::FILE].is_object());
}
