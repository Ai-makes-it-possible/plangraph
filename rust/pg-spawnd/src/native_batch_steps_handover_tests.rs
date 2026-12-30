use super::*;
use pg_spawnd::{
    step_runner::{Inputs, Limits, Outcome, Runner, StageSink, StepActions},
    step_runner_log::StepLog,
};
use pg_worker_core::batch_steps::BatchSteps;

const PR: u64 = 7;
const CI_RUN: u64 = 13;
const ATTEMPT: u32 = 2;
const SESSION: &str = "fixture-session";

fn checkpoint(fixture: &Fixture) -> Value {
    let at = chrono::Utc::now().timestamp_millis();
    let output = |step: Value, result| {
        let mut step = step;
        step["result"] = json!({"status": "completed", "output": result});
        step
    };
    let base = &fixture.actions.services.base;
    let head = &fixture.head;
    let path = fixture.actions.host.cwd.to_str().unwrap();
    let stamp = fixture.stamp.to_str().unwrap();
    let steps = [
        output(
            json!({"type": "claim", "items": ITEMS}),
            json!({"claim": "fixture-claim"}),
        ),
        output(
            json!({"type": "worktree", "claim": "fixture-claim", "base": base}),
            json!({"worktree": path}),
        ),
        output(
            json!({"type": "write", "worktree": path, "brief": "fixture brief"}),
            json!({"head": head, "session": SESSION}),
        ),
        output(
            json!({"type": "fast_checks", "head": head}),
            json!({"stamp": stamp}),
        ),
        output(
            json!({"type": "review", "head": head, "stamp": stamp}),
            json!({"verdict": "accept", "review": READER}),
        ),
        output(
            json!({"type": "push", "head": head, "stamp": stamp, "review": READER}),
            json!({"pr": PR}),
        ),
        output(
            json!({"type": "ci_class", "head": head, "pr": PR}),
            json!({"classification": "green", "run": CI_RUN, "attempt": ATTEMPT}),
        ),
        output(
            json!({"type": "train_join", "head": head, "pr": PR, "run": CI_RUN, "attempt": ATTEMPT}),
            json!({"train": "fixture-train", "manifest": "fixture-manifest"}),
        ),
    ];
    let rows = steps.into_iter().enumerate().map(|(index, step)| json!({
        "step": step,
        "stage": {"step_index": index, "attempt": 1, "started_at_ms": at, "ended_at_ms": at},
    })).collect::<Vec<_>>();
    json!({"version":1, "repo": fixture.actions.services.repo,
        "batch_key": fixture.actions.services.batch, "rows": rows})
}

fn resume(fixture: &mut Fixture, checkpoint: Value) -> Runner {
    let steps: BatchSteps = serde_json::from_value(checkpoint).unwrap();
    let config = &fixture.actions.services;
    let inputs = Inputs {
        repo: config.repo.clone(),
        batch_key: config.batch.clone(),
        items: ITEMS.map(str::to_owned).into(),
        base: config.base.clone(),
        brief: "fixture brief".into(),
    };
    steps.validate().unwrap();
    let mut log = StepLog {
        path: fixture.actions.steps.clone(),
        journal_repo: None,
        item_keys: inputs.items.clone(),
        base: inputs.base.clone(),
    };
    log.record(&steps).unwrap();
    let saved = serde_json::from_slice(&fs::read(&log.path).unwrap()).unwrap();
    let runner = Runner::resume(inputs, Limits::default(), saved).unwrap();
    fixture.actions.record["session_id"] = json!(SESSION);
    fixture.actions.restore(runner.steps()).unwrap();
    runner
}

struct ReplayOnly;

impl StageSink for ReplayOnly {
    fn record(&mut self, _: &BatchSteps) -> Result<(), String> {
        panic!("a saved train result must not run another step");
    }
}

#[test]
fn a_saved_train_join_publishes_the_queue_wire_receipt_once() {
    let mut fixture = Fixture::new();
    fixture.review();
    let saved = checkpoint(&fixture);
    let mut runner = resume(&mut fixture, saved.clone());
    let mut clock = || -> i64 { panic!("a terminal replay needs no new clock reading") };
    assert_eq!(
        runner.run(&mut fixture.actions, &mut ReplayOnly, &mut clock),
        Outcome::Joined {
            train: "fixture-train".into(),
            manifest: "fixture-manifest".into()
        }
    );
    fixture.actions.finish_joined(runner.steps()).unwrap();

    let state = fixture.actions.host.state.clone();
    let owned = chain_record::owned(&state, WRITER, false);
    let published = Receipt::<Landing>::deserialize(&owned[Landing::FILE]).unwrap();
    let vote = Receipt::<Vote>::deserialize(&owned[Vote::FILE]).unwrap();
    let admission = Receipt::<Admission>::deserialize(&owned[Admission::FILE]).unwrap();
    assert_eq!(published.common.state, "handed over");
    assert_eq!(published.common.writer_run_id, WRITER);
    assert_eq!(published.common.repository, admission.common.repository);
    assert_eq!(published.common.batch_id, admission.common.batch_id);
    assert_eq!(published.common.items, admission.common.items);
    assert!(published.common.time >= vote.common.time);
    assert_eq!(published.detail.number, PR);
    assert_eq!(published.detail.reviewed_head, vote.detail.head);
    assert!(published.detail.merge_commit.is_none());
    assert!(published.detail.merge_run_id.is_none());
    assert!(published.detail.merge_time.is_none());
    let seat = record_file::read_json(&fixture.seat_path).unwrap();
    assert_eq!(seat["review_base"], vote.detail.basis);
    assert_eq!(vote.detail.basis["diff_base"], vote.detail.seats[0].from);

    let pending = fixture
        .actions
        .host
        .record_path
        .with_file_name("chain")
        .join("landing.json.notify-pending");
    fs::write(&pending, "").unwrap();
    let runner = resume(&mut fixture, saved);
    fixture.actions.finish_joined(runner.steps()).unwrap();
    assert!(!pending.exists());
    assert_eq!(
        chain_record::read::<Landing>(&state, WRITER).unwrap(),
        Some(published)
    );
}

#[test]
fn handover_refuses_incomplete_or_conflicting_proof_and_can_retry_publication() {
    let mut fixture = Fixture::new();
    fixture.review();
    let saved = checkpoint(&fixture);
    let mut incomplete = saved.clone();
    incomplete["rows"].as_array_mut().unwrap().pop().unwrap();
    let state = fixture.actions.host.state.clone();
    let incomplete: BatchSteps = serde_json::from_value(incomplete).unwrap();
    assert!(fixture.actions.publish_handover(&incomplete).is_err());
    assert!(chain_record::read::<Landing>(&state, WRITER)
        .unwrap()
        .is_none());

    for (field, wrong) in [("run", json!(CI_RUN + 1)), ("attempt", json!(ATTEMPT + 1))] {
        let mut wrong_ci = saved.clone();
        wrong_ci["rows"][7]["step"][field] = wrong;
        let wrong_ci: BatchSteps = serde_json::from_value(wrong_ci).unwrap();
        assert!(
            fixture.actions.publish_handover(&wrong_ci).is_err(),
            "{field}"
        );
        assert!(chain_record::read::<Landing>(&state, WRITER)
            .unwrap()
            .is_none());
    }

    let vote_path = fixture
        .actions
        .host
        .record_path
        .with_file_name("chain")
        .join(Vote::FILE);
    let vote = fs::read(&vote_path).unwrap();
    fs::remove_file(&vote_path).unwrap();
    let runner = resume(&mut fixture, saved.clone());
    assert_eq!(
        fixture.actions.finish_joined(runner.steps()).unwrap_err(),
        "local accepted vote missing"
    );
    assert!(chain_record::read::<Landing>(&state, WRITER)
        .unwrap()
        .is_none());
    assert_eq!(fixture.actions.record["status"], "completed");

    let mut wrong_vote: Value = serde_json::from_slice(&vote).unwrap();
    wrong_vote["seats"][0]["from"] = json!(&fixture.head);
    fs::write(&vote_path, wrong_vote.to_string()).unwrap();
    assert_eq!(
        fixture.actions.finish_joined(runner.steps()).unwrap_err(),
        "saved vote differs from the accepted review at handover"
    );
    assert!(chain_record::read::<Landing>(&state, WRITER)
        .unwrap()
        .is_none());

    fs::write(&vote_path, vote).unwrap();
    let runner = resume(&mut fixture, saved.clone());
    fixture.actions.finish_joined(runner.steps()).unwrap();
    let published = chain_record::read::<Landing>(&state, WRITER)
        .unwrap()
        .unwrap();

    let mut conflicting = saved;
    conflicting["rows"][5]["step"]["result"]["output"]["pr"] = json!(PR + 1);
    conflicting["rows"][6]["step"]["pr"] = json!(PR + 1);
    conflicting["rows"][7]["step"]["pr"] = json!(PR + 1);
    let runner = resume(&mut fixture, conflicting);
    assert_eq!(
        fixture.actions.finish_joined(runner.steps()).unwrap_err(),
        "existing handover conflicts with the saved train join"
    );
    assert_eq!(
        chain_record::read::<Landing>(&state, WRITER).unwrap(),
        Some(published)
    );
}
