use super::{fixture, open, save_exact, seed, FixtureAuthority, Handoff};
use crate::step_runner::{Inputs, Limits, Outcome, Runner, StageSink, StepActions};
use pg_worker_core::batch_steps::{
    BatchSteps, CiClass, Claim, Classification, FastChecks, Fix, Push, Review, TrainJoin, Worktree,
    Write,
};
use pg_worker_core::run::chain_record::{self, Landing, Receipt};
use serde_json::{json, Value};

/// The durable read-back compares the entire handover receipt, including item revisions.
#[test]
fn native_batch_landing_rereads_the_exact_handover() {
    let (publication, mut runner) = fixture();
    let root = tempfile::tempdir().unwrap();
    let green = CiClass {
        classification: Classification::Green,
        run: 19,
        attempt: 2,
    };
    seed(root.path(), &publication);
    let first = open(root.path(), &publication).unwrap();
    runner.visible = true;
    first
        .publish_ready(root.path(), &mut runner, &mut FixtureAuthority::new(true))
        .unwrap();
    let proof = Handoff::bind(publication.clone(), 7, &green, None).unwrap();
    let receipt = proof.receipt();
    save_exact(
        root.path(),
        &Receipt {
            common: receipt.common.clone(),
            detail: proof,
        },
    )
    .unwrap();
    let journal = root.path().join("run-lifecycle/published");
    let watermark = std::fs::read(&journal).unwrap();
    std::fs::write(&journal, b"unreadable").unwrap();
    assert!(save_exact(root.path(), &receipt).is_err());
    assert_eq!(
        chain_record::read::<Landing>(root.path(), "run-fixture").unwrap(),
        Some(receipt.clone())
    );
    std::fs::write(journal, watermark).unwrap();
    drop(first);
    let replay = open(root.path(), &publication).unwrap();
    runner.pull["state"] = json!("closed");
    assert_eq!(
        replay
            .handover(
                root.path(),
                &mut runner,
                &mut FixtureAuthority::new(true),
                7,
                &green
            )
            .unwrap(),
        receipt
    );
    assert_eq!(
        chain_record::read::<Landing>(root.path(), "run-fixture").unwrap(),
        Some(receipt.clone())
    );
    let superseded = CiClass {
        attempt: 3,
        ..green
    };
    assert!(replay
        .handover(
            root.path(),
            &mut runner,
            &mut FixtureAuthority::new(true),
            7,
            &superseded
        )
        .is_err());
    let mut wrong = receipt;
    wrong.common.items[0].revision = "r2".into();
    assert!(save_exact(root.path(), &wrong).is_err());
}

/// An existing runner at its last step has one legitimate provider call left.
#[derive(Default)]
struct LegacyTrain(usize);

impl StepActions for LegacyTrain {
    fn claim(&mut self, _: &[String]) -> Result<Claim, String> {
        unreachable!()
    }
    fn worktree(&mut self, _: &str, _: &str) -> Result<Worktree, String> {
        unreachable!()
    }
    fn write(&mut self, _: &str, _: &str) -> Result<Write, String> {
        unreachable!()
    }
    fn fast_checks(&mut self, _: &str) -> Result<FastChecks, String> {
        unreachable!()
    }
    fn review(&mut self, _: &str, _: &str) -> Result<Review, String> {
        unreachable!()
    }
    fn fix(&mut self, _: &str, _: &str, _: &str) -> Result<Fix, String> {
        unreachable!()
    }
    fn push(&mut self, _: &str, _: &str, _: &str) -> Result<Push, String> {
        unreachable!()
    }
    fn ci_class(&mut self, _: &str, _: u64) -> Result<CiClass, String> {
        unreachable!()
    }

    fn train_join(
        &mut self,
        head: &str,
        pr: u64,
        run: u64,
        attempt: u32,
    ) -> Result<TrainJoin, String> {
        assert_eq!(
            (head, pr, run, attempt),
            ("2".repeat(40).as_str(), 7, 19, 2)
        );
        self.0 += 1;
        Ok(TrainJoin {
            train: "fixture-train".into(),
            manifest: "fixture-manifest".into(),
        })
    }
}

#[derive(Default)]
struct Sink(Option<Value>);

impl StageSink for Sink {
    fn record(&mut self, steps: &BatchSteps) -> Result<(), String> {
        self.0 = Some(serde_json::to_value(steps).unwrap());
        Ok(())
    }
}

/// The legacy runner retains a successful join and terminal replay beside the durable handoff.
#[test]
fn native_batch_landing_preserves_legacy_train_after_durable_handoff() {
    let (publication, mut forge) = fixture();
    let state = tempfile::tempdir().unwrap();
    seed(state.path(), &publication);
    let writer = open(state.path(), &publication).unwrap();
    forge.visible = true;
    let ci = CiClass {
        classification: Classification::Green,
        run: 19,
        attempt: 2,
    };
    writer
        .publish_ready(state.path(), &mut forge, &mut FixtureAuthority::new(true))
        .unwrap();
    writer
        .handover(
            state.path(),
            &mut forge,
            &mut FixtureAuthority::new(true),
            7,
            &ci,
        )
        .unwrap();

    let input = Inputs {
        repo: "demo/repo".into(),
        batch_key: "fixture".into(),
        items: vec!["demo:ONE".into()],
        base: "1".repeat(40),
        brief: "fixture-brief".into(),
    };
    let head = publication.head;
    let done = |output| json!({"status":"completed","output":output});
    let steps = [
        json!({"type":"claim","items":input.items,"result":done(json!({"claim":"fixture-claim"}))}),
        json!({"type":"worktree","claim":"fixture-claim","base":input.base,
            "result":done(json!({"worktree":"fixture-worktree"}))}),
        json!({"type":"write","worktree":"fixture-worktree","brief":input.brief,
            "result":done(json!({"head":head,"session":"fixture-session"}))}),
        json!({"type":"fast_checks","head":head,"result":done(json!({"stamp":"fixture-stamp"}))}),
        json!({"type":"review","head":head,"stamp":"fixture-stamp",
            "result":done(json!({"verdict":"accept","review":"run-review"}))}),
        json!({"type":"push","head":head,"stamp":"fixture-stamp","review":"run-review",
            "result":done(json!({"pr":7}))}),
        json!({"type":"ci_class","head":head,"pr":7,"result":done(json!(ci))}),
    ];
    let rows: Vec<_> = steps
        .into_iter()
        .enumerate()
        .map(|(i, step)| {
            json!({
                "step":step,"stage":{"step_index":i,"attempt":1,"started_at_ms":i,"ended_at_ms":i}
            })
        })
        .collect();
    let prefix = serde_json::from_value(
        json!({"version":1,"repo":input.repo,"batch_key":input.batch_key,"rows":rows}),
    )
    .unwrap();
    let mut runner = Runner::resume(input.clone(), Limits::default(), prefix).unwrap();
    let mut actions = LegacyTrain::default();
    let mut sink = Sink::default();
    let joined = runner.run(&mut actions, &mut sink, &mut || 10);
    assert!(matches!(&joined, Outcome::Joined { train, manifest }
        if train == "fixture-train" && manifest == "fixture-manifest"));
    let saved = serde_json::from_value(sink.0.take().unwrap()).unwrap();
    let mut replay = Runner::resume(input, Limits::default(), saved).unwrap();
    assert_eq!(replay.run(&mut actions, &mut sink, &mut || 11), joined);
    assert_eq!(actions.0, 1);
    assert!(sink.0.is_none());
}
