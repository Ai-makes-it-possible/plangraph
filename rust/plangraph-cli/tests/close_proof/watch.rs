use super::*;
use pg_worker_core::run::chain_record::{
    self, Activation, Common, GoalAnswer, Install, Item as ChainItem, Receipt, Step,
};
use plangraph_cli::close_proof::{Disposition, LiveEvidence};

/// A receipt and its watched answer describe the same installed activation.
fn install(plan: &Acceptance) -> Activation {
    Activation::watched(
        "fixture:RUNTIME".into(),
        "a".repeat(40),
        "node-a".into(),
        "activation-1".into(),
        "b".repeat(40),
        110,
        plan.digest().into(),
    )
}

/// Each computer in the deployment scope must currently contain the merge.
#[test]
fn one_computer_behind_keeps_it_open() {
    let item = Item {
        key: "fixture:TWO",
        kind: "lane",
        done: "Merged.",
        evidence_kinds: &[],
    };
    let mut facts = Proofs {
        merged: true,
        required_installs: BTreeSet::from(["node-a".into(), "node-b".into()]),
        current_installs: BTreeSet::from(["node-a".into()]),
        ..Proofs::default()
    };
    assert_eq!(
        facts.decide(&item, None),
        Err(Refusal(vec!["installation on node-b".into()]))
    );
    facts.current_installs.insert("node-b".into());
    assert_eq!(facts.decide(&item, None), Ok(()));
}

/// Two ordinary ticks can finish a watch on the receipt published at activation.
#[test]
fn an_activation_and_two_ticks_finish_the_watch() {
    let plan = live_plan();
    let mut row = install(&plan);
    let goals = ["Healthy"];
    assert_eq!(row.due(&goals, 111, 7200), goals);
    assert!(!row.observe("Healthy", GoalAnswer::Passed, 111, &goals, 7200));
    assert!(row.due(&goals, 112, 7200).is_empty());
    let end = 111 + 7_200_000;
    assert_eq!(row.due(&goals, end, 7200), goals);
    assert!(!row.observe("Healthy", GoalAnswer::Passed, end, &goals, 7200));
    assert_eq!(row.watch_end_ms(), Some(end));
    assert!(row.due(&goals, end + 1, 7200).is_empty());
}

/// A failed observation is sticky for this binding and only its first failure asks for an incident.
#[test]
fn the_first_failure_marks_an_install_for_incident_reporting() {
    let mut row = install(&live_plan());
    assert!(!row.observe("Healthy", GoalAnswer::Unclear, 111, &["Healthy"], 7200));
    assert!(row.observe("Healthy", GoalAnswer::Failed, 112, &["Healthy"], 7200));
    assert!(!row.observe("Healthy", GoalAnswer::Failed, 113, &["Healthy"], 7200));
    assert!(!row.observe("Healthy", GoalAnswer::Passed, 114, &["Healthy"], 7200));
    assert!(row.due(&["Healthy"], 115, 7200).is_empty());
    assert_eq!(row.watch_end_ms(), None);
}

/// The file and its point words are exact proof identities.
fn live_plan() -> Acceptance {
    Acceptance::parse(
        "RUNTIME",
        br#"
key = "fixture:RUNTIME"
[[checks]]
point = "Healthy"
live = { command = ["probe", "health"], expected = "ok\n", timeout_secs = 2, computers = ["node-a"] }
"#,
    )
    .unwrap()
}

#[test]
fn a_receipt_alone_does_not_close_an_item() {
    let plan = live_plan();
    let row = install(&plan);
    let item = Item {
        key: "fixture:RUNTIME",
        kind: "lane",
        done: "Live: Healthy.",
        evidence_kinds: &[],
    };
    let mut proofs = Proofs {
        merged: true,
        ci_run: Some(1),
        reviewed: true,
        live: vec![LiveEvidence {
            receipt_computer: row.computer.clone(),
            receipt_activation: row.activation.clone(),
            receipt_revision: row.revision.clone(),
            merge_commit: row.merge_commit().unwrap().into(),
            merged_at_ms: 100,
            observed_at_ms: 10_000_000,
            watch_secs: 7200,
            incident_during_watch: false,
            install: row,
        }],
        ..Proofs::default()
    };
    assert_eq!(
        proofs.decide(&item, Some(&plan)),
        Err(Refusal(vec!["Healthy".into()])),
    );
    let install = &mut proofs.live[0].install;
    install.observe("Healthy", GoalAnswer::Passed, 120, &["Healthy"], 7200);
    install.observe("Healthy", GoalAnswer::Passed, 7_200_120, &["Healthy"], 7200);
    assert!(proofs.decide(&item, Some(&plan)).is_ok());
    proofs.live[0].receipt_activation = "new-activation".into();
    assert!(proofs.decide(&item, Some(&plan)).is_err());
}

/// A timestamp, activation or declaration mismatch invalidates even genuine command passes.
#[test]
fn an_answer_before_the_merge_does_not_count() {
    let plan = live_plan();
    let mut row = install(&plan);
    row.observe("Healthy", GoalAnswer::Passed, 111, &["Healthy"], 7200);
    row.observe("Healthy", GoalAnswer::Passed, 7_200_111, &["Healthy"], 7200);
    assert!(!row.proves("Healthy", 112, 7_200_111, 7200));
    assert!(row.proves("Healthy", 109, 7_200_111, 7200));
}

/// An unclear result leaves the due phase outstanding until a later pass.
#[test]
fn an_unclear_answer_keeps_it_open() {
    let mut row = install(&live_plan());
    row.observe("Healthy", GoalAnswer::Passed, 111, &["Healthy"], 7200);
    row.observe(
        "Healthy",
        GoalAnswer::Unclear,
        7_200_111,
        &["Healthy"],
        7200,
    );
    assert!(!row.proves("Healthy", 109, 7_200_111, 7200));
    assert_eq!(row.due(&["Healthy"], 7_200_112, 7200), ["Healthy"]);
}

/// A definition edit makes the old proof unusable even if the test name stays the same.
#[test]
fn changed_words_of_a_point_need_a_new_proof() {
    let before = br#"key = "fixture:EDIT"
[[checks]]
point = "First"
test = { file = "rust/example/tests/sample.rs", name = "first" }
"#;
    let plan = Acceptance::parse("EDIT", before).unwrap();
    let item = Item {
        key: "fixture:EDIT",
        kind: "lane",
        done: "By test: First.",
        evidence_kinds: &[],
    };
    let Check::Test(test) = plan.for_item(&item).unwrap()[0] else {
        panic!("expected test");
    };
    let proofs = Proofs {
        merged: true,
        ci_run: Some(1),
        reviewed: true,
        tests: vec![TestProof {
            test: test.clone(),
            run: 1,
            point: "First".into(),
            acceptance_digest: plan.digest().into(),
        }],
        ..Proofs::default()
    };
    assert!(proofs.decide(&item, Some(&plan)).is_ok());
    let after = std::str::from_utf8(before)
        .unwrap()
        .replace("First", "Edited");
    let later = Acceptance::parse("EDIT", after.as_bytes()).unwrap();
    let current = Item {
        done: "By test: Edited.",
        ..item
    };
    assert_eq!(
        proofs.decide(&current, Some(&later)),
        Err(Refusal(vec!["Edited".into()]))
    );
}

/// The shadow expires on its UTC timestamp and excludes an item with an acceptance file.
#[test]
fn the_shadow_changes_no_close() {
    let item = Item {
        key: "fixture:RUNTIME",
        kind: "lane",
        done: "Live: Healthy.",
        evidence_kinds: &[],
    };
    let expiry = chrono::DateTime::parse_from_rfc3339("2026-12-27T16:00:00Z")
        .unwrap()
        .to_utc();
    let proofs = Proofs::default();
    assert!(matches!(
        proofs.close_proof(
            &item,
            None,
            Some(expiry),
            expiry - chrono::Duration::seconds(1)
        ),
        Disposition::WouldRefuse(_),
    ));
    assert!(matches!(
        proofs.close_proof(&item, None, Some(expiry), expiry),
        Disposition::Refuse(_),
    ));
    assert!(matches!(
        proofs.close_proof(
            &item,
            Some(&live_plan()),
            Some(expiry),
            expiry - chrono::Duration::seconds(1)
        ),
        Disposition::Refuse(_),
    ));
}

#[test]
fn an_unreadable_journal_closes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let run = temp.path().join("runs/run-writer");
    std::fs::create_dir_all(&run).unwrap();
    let record = Receipt {
        common: Common {
            schema: 1,
            attempt: 1,
            batch_id: "run-writer".into(),
            writer_run_id: "run-writer".into(),
            repository: "fixture/repo".into(),
            items: vec![ChainItem {
                key: "fixture:RUNTIME".into(),
                revision: "a".repeat(40),
            }],
            time: "2026-12-26T16:00:00Z".parse().unwrap(),
            state: "watching".into(),
            reason: Some("waiting for second check".into()),
        },
        detail: Install {
            entries: vec![install(&live_plan())],
        },
    };
    let path = run.join("chain").join(Install::FILE);
    chain_record::write(temp.path(), &record).unwrap();
    let first = std::fs::read(&path).unwrap();
    let prior_time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(prior_time))
        .unwrap();
    chain_record::write(temp.path(), &record).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), first);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        prior_time
    );
    assert_eq!(
        chain_record::read::<Install>(temp.path(), "run-writer")
            .unwrap()
            .unwrap(),
        record
    );
    std::fs::write(&path, r#"{"schema":99}"#).unwrap();
    assert!(chain_record::read::<Install>(temp.path(), "run-writer").is_err());
}
