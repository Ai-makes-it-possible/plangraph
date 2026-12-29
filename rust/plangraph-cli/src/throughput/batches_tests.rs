use super::*;
use pg_worker_core::run::chain_record::State;
use serde_json::{json, Value};

const NOW: i64 = 1_798_279_200;
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REPO: &str = "example/sample";

/// Build a typed receipt from the producer's wire format.
fn receipt(step: Step, state: &str, fields: Value) -> ChainRecord {
    let mut shared = json!({
        "schema": 1, "attempt": 1, "batch_id": "pick-fixture",
        "writer_run_id": "run-fixture", "repository": REPO, "items": [{"key":"sample:BUILD","revision":1}],
        "time": "2026-12-26T10:00:00Z", "state": state, "reason": "fixture reason",
    });
    shared
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    ChainRecord::decode(step, shared).unwrap()
}

/// Use each producer's canonical file, including a controller-owned merge and close.
fn full() -> Vec<(Step, ChainRecord)> {
    let at = "2026-12-26T10:00:00Z";
    [
        (Step::Pick, "done", json!({"wish":"sample:WISH","card_digest":"card","brief_digest":"brief","created":at,"expires":at,"start_given_by":"owner"})),
        (Step::Admission, "done", json!({"claimant":"writer","epochs":{"sample:BUILD":1},"computer":"fixture-node","branch":"batch/fixture","base":HEAD})),
        (Step::Write, "done", json!({"head":HEAD,"basis":HEAD,"gate_results":{"tests":"passed"},"check_stamp":"stamp","saved_step":"tested"})),
        (Step::Vote, "done", json!({"head":HEAD,"basis":HEAD,"seats":[{"computer":"fixture-review","run_id":"run-review","served_family":"example","from":HEAD,"through":HEAD,"verdict":"accept","high":0,"med":0,"low":0,"guarded_path_sentence":""}],"waiting_seats":[]})),
        (Step::LandingQueue, "merged", json!({"number":42,"reviewed_head":HEAD,"merge_run_id":"123","merge_commit":HEAD,"merge_time":at,"since":at})),
        (Step::Install, "done", json!({"entries":[{"computer":"fixture-install","merge_commit_contained":true,"activation":"activation","revision":HEAD,"acceptance_digest":"digest","answers":{"goal":"passed"},"watch_start":at,"watch_end":at}]})),
        (Step::Outcome, "done", json!({"missing_goals":[],"proofs":{"goal":{"line":"Goal passed","reference":format!("https://github.com/{REPO}/pull/42")}}})),
    ].into_iter().map(|(step,state,fields)| (step, receipt(step,state,fields))).collect()
}

/// Add a trusted writer record to a set of receipts without inventing missing steps.
fn run(records: Vec<(Step, ChainRecord)>) -> Run {
    Run {
        id: "run-fixture".into(),
        computer: "fixture-node".into(),
        batch: None,
        receipts: records,
    }
}

#[test]
fn a_full_batch_has_eight_steps_with_times() {
    let rows = project([run(full())], NOW);
    let steps = &rows[0].steps;
    assert_eq!(steps.len(), 8);
    assert!(steps
        .iter()
        .all(|step| step.state == Status::Done && step.at.is_some()));
    assert_eq!(
        steps[4].link.as_deref(),
        Some("https://github.com/example/sample/pull/42")
    );
    assert_eq!(steps[6].proofs[0].line, "Goal passed");
    assert_eq!(steps[7].at, Some(NOW));
}

/// Replace the active claim with the release receipt written by the producer.
fn released_admission(reason: Option<&str>) -> Vec<(Step, ChainRecord)> {
    let mut records = full();
    let mut value = serde_json::to_value(&records[1].1).unwrap();
    value["attempt"] = json!(2);
    value["state"] = json!("released");
    value["reason"] = json!(reason);
    records[1].1 = ChainRecord::decode(Step::Admission, value).unwrap();
    records
}

/// A normally retired claim still proves the batch passed admission.
#[test]
fn admission_released_after_merge_is_done() {
    let reason = Some("landing merged");
    let rows = project([run(released_admission(reason))], NOW);
    let step = &rows[0].steps[1];
    assert_eq!(step.state, Status::Done);
    assert_eq!(step.reason.as_deref(), reason);
}

/// Other ways an admission was released remain visible as interruptions.
#[test]
fn admission_released_without_merge_is_broken() {
    for reason in [
        Some("landing refused"),
        Some("landing handover ended"),
        Some("successful writer has no landing receipt after 48 hours"),
        Some("writer ended before landing handoff"),
        None,
    ] {
        let rows = project([run(released_admission(reason))], NOW);
        let step = &rows[0].steps[1];
        assert_eq!(step.state, Status::Broken);
        assert_eq!(step.reason.as_deref(), reason);
    }
}

#[test]
fn a_missing_record_is_shown_as_missing_and_cannot_close_a_batch() {
    let mut records = full();
    records.retain(|(step, _)| !matches!(step, Step::Pick | Step::Outcome));
    let rows = project([run(records)], NOW);
    for index in [0, 6] {
        assert_eq!(rows[0].steps[index].state, Status::Missing);
        assert_eq!(rows[0].steps[index].at, None);
    }
    assert_eq!(rows[0].steps[4].state, Status::Done);
    assert_eq!(rows[0].steps[5].state, Status::Done);
}

#[test]
fn a_batch_counts_once_on_its_writer_computer() {
    let rows = project([run(full()), run(full())], NOW);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].computer, "fixture-node");
    assert!(project([run(full())], NOW + 2 * 86_400 + 1).is_empty());
}

#[test]
fn a_waiting_step_names_its_reason() {
    let mut records = full();
    let vote = &mut records[3].1.header;
    vote.state = State::Waiting;
    vote.reason = Some("Waiting for a reviewing seat".into());
    let rows = project([run(records)], NOW);
    assert_eq!(rows[0].steps[3].state, Status::Waiting);
    assert_eq!(
        rows[0].steps[3].reason.as_deref(),
        Some("Waiting for a reviewing seat")
    );
}

#[test]
fn remote_files_require_the_fetchers_digest_and_the_controller_owns_outcome() {
    use pg_worker_core::run::chain_record::write;
    use sha2::{Digest, Sha256};
    use std::fs;

    let root = tempfile::tempdir().unwrap();
    let run = root.path().join("runs/run-fixture");
    let mut receipts = full();
    for (step, row) in &receipts {
        write(&run, *step, row).unwrap();
    }
    let base = json!({"run_id":"run-fixture","host":"fixture-node"});
    fs::write(run.join("record.json"), base.to_string()).unwrap();
    let read_runs = || read(root.path(), "fixture-controller", &Default::default()).runs;
    assert!(project(read_runs(), NOW).is_empty());

    let folder = root.path().join("run-lifecycle");
    fs::create_dir(&folder).unwrap();
    let mut remote = base;
    let digest = |step: Step| {
        format!(
            "{:x}",
            Sha256::digest(fs::read(run.join("chain").join(step.file())).unwrap())
        )
    };
    remote["chain"] =
        json!({"admission.json":digest(Step::Admission),"outcome.json":digest(Step::Outcome)});
    fs::write(
        folder.join("owner-projection.json"),
        json!({
            "hosts":{"fixture-node":{"runs":{"run-fixture":remote}}}
        })
        .to_string(),
    )
    .unwrap();
    let rows = project(read_runs(), NOW);
    assert_eq!(rows[0].steps[1].state, Status::Done);
    assert_eq!(rows[0].steps[2].state, Status::Missing);
    assert_eq!(rows[0].steps[4].state, Status::Done);
    assert_eq!(rows[0].steps[6].state, Status::Done);

    receipts[1].1.header.attempt = 2;
    write(&run, Step::Admission, &receipts[1].1).unwrap();
    fs::remove_file(run.join("chain/outcome.json")).unwrap();
    let rows = project(read_runs(), NOW);
    assert_eq!(rows[0].steps[1].state, Status::Missing);
    assert_eq!(rows[0].steps[6].state, Status::Missing);
}

#[test]
fn a_contradictory_attempt_or_old_head_does_not_prove_review() {
    let mut differing = full();
    differing[3].1.header.reason = Some("different contents at the same attempt".into());
    let rows = project([run(full()), run(differing)], NOW);
    assert_eq!(rows[0].steps[3].state, Status::Missing);

    let mut stale = full();
    if let Evidence::Write(write) = &mut stale[2].1.evidence {
        write.head = Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into());
    }
    let rows = project([run(stale)], NOW);
    assert_eq!(rows[0].steps[3].state, Status::Missing);
    assert_eq!(rows[0].steps[4].state, Status::Missing);
}

/// A new headless write cannot reuse proof from the prior attempt.
#[test]
fn a_new_write_attempt_without_a_head_withholds_old_review_and_landing() {
    let mut records = full();
    let mut pending = records[2].1.clone();
    pending.header.attempt = 2;
    pending.header.state = State::Running;
    let Evidence::Write(write) = &mut pending.evidence else {
        unreachable!();
    };
    write.head = None;
    records.push((Step::Write, pending));
    let rows = project([run(records)], NOW);
    assert_eq!(rows[0].steps[2].state, Status::Running);
    assert_eq!(rows[0].steps[3].state, Status::Missing);
    assert_eq!(rows[0].steps[4].state, Status::Missing);
}

#[test]
fn batches_needing_attention_precede_newer_finished_batches() {
    let one_fault = |id: &str, state| {
        let (step, mut record) = full().remove(3);
        record.header.state = state;
        record.header.batch_id = id.into();
        record.header.writer_run_id = format!("run-{id}");
        record.header.time = "2026-12-26T09:00:00Z".into();
        Run {
            id: record.header.writer_run_id.clone(),
            computer: "fixture-node".into(),
            batch: None,
            receipts: vec![(step, record)],
        }
    };
    let rows = project(
        [
            run(full()),
            one_fault("waiting", State::Waiting),
            one_fault("broken", State::Broken),
        ],
        NOW,
    );
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["broken", "waiting", "pick-fixture"]
    );
}

#[test]
fn a_new_activation_supersedes_the_failed_watch_on_its_computer() {
    use pg_worker_core::run::chain_record::Answer;
    let mut records = full();
    if let Evidence::Install(install) = &mut records[5].1.evidence {
        let mut failed = install.entries[0].clone();
        failed.watch_start = "2026-12-26T09:59:00Z".into();
        failed.answers.insert("goal".into(), Answer::Failed);
        install.entries.insert(0, failed);
    }
    let rows = project([run(records)], NOW);
    assert_eq!(rows[0].steps[5].state, Status::Done);
}
