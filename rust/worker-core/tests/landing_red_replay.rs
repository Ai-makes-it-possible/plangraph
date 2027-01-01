//! Replay a controller refusal and a repaired writer's handover through the receipt store.

use std::{fmt::Debug, fs, path::Path};

use chrono::{DateTime, Utc};
use pg_worker_core::run::{
    chain_record::{self, Common, Item, Landing, LandingQueue, Receipt, Seat, Step, Vote, Write},
    lifecycle,
};
use serde_json::{json, Value};

const RUN: &str = "run-fixturewriter";
const BASE: &str = "1111111111111111111111111111111111111111";
const RED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REPAIRED_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const RED_RUN: &str = "run-42";
const PULL: u64 = 7;

/// Give each synthetic publication a fixed, distinguishable timestamp.
fn at(offset: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000 + offset, 0).unwrap()
}

/// Seed the run record whose chain the lifecycle consumer is allowed to see.
fn register(state: &Path, controller: bool) {
    fs::create_dir(state).unwrap();
    let record = state.join("runs").join(RUN).join("record.json");
    lifecycle::publish(
        state,
        &record,
        &json!({
            "run_id": RUN,
            "status": "running",
            "role": "implement",
            "run_kind": "native-codex",
            "origin_receipt": controller,
        }),
    )
    .unwrap();
}

/// Bind a receipt to the same writer and ordered roster across all steps.
fn receipt<T>(attempt: u64, state: &str, time: DateTime<Utc>, detail: T) -> Receipt<T> {
    Receipt {
        common: Common {
            schema: chain_record::SCHEMA,
            batch_id: "batch-fixture".into(),
            writer_run_id: RUN.into(),
            repository: "synthetic/replay".into(),
            items: vec![
                Item {
                    key: "synthetic:ONE".into(),
                    revision: "r1".into(),
                },
                Item {
                    key: "synthetic:TWO".into(),
                    revision: "r2".into(),
                },
            ],
            time,
            attempt,
            state: state.into(),
            reason: None,
        },
        detail,
    }
}

/// Supply the synthetic output of a checked write.
fn checked(head: &str, stamp: &str) -> Write {
    Write {
        head: head.into(),
        basis: json!({"base": BASE}),
        gates: vec![],
        check_stamp: stamp.into(),
        saved_step: "checked".into(),
    }
}

/// Supply a fixture other-family seat on the exact head for this write.
fn accepted(write: &Write, review_run: &str) -> Vote {
    Vote {
        head: write.head.clone(),
        basis: write.basis.clone(),
        seats: vec![Seat {
            computer: "fixture-review-worker".into(),
            run_id: review_run.into(),
            served_family: "claude".into(),
            from: BASE.into(),
            through: write.head.clone(),
            verdict: "ACCEPT".into(),
            high: 0,
            med: 0,
            low: 0,
            guarded_paths: "none".into(),
        }],
        waiting: vec![],
        summary: None,
    }
}

/// Create a handover without any queue or merge result attached.
fn handover(head: &str, since: DateTime<Utc>) -> Landing {
    Landing {
        number: PULL,
        reviewed_head: head.into(),
        merge_run_id: None,
        merge_commit: None,
        merge_time: None,
        since,
    }
}

/// Reopen the journal at a saved cursor and return the latest exposed chain.
fn read_chain(state: &Path, cursor: u64, next: u64) -> Value {
    let page = lifecycle::page(state, cursor).unwrap();
    assert_eq!(page["next_cursor"], next);
    assert_eq!(page["more"], false);
    let rows = page["rows"].as_array().unwrap();
    assert_eq!(rows.len() as u64, next - cursor);
    let row = rows.last().unwrap();
    assert_eq!(row["run_id"], RUN);
    assert_eq!(row["seq"], next);
    row["chain"].clone()
}

/// Compare the stored receipt and the consumer's payload to the same expected row.
fn assert_seen<T: Step + Debug>(state: &Path, chain: &Value, expected: &Receipt<T>) {
    assert_eq!(
        chain_record::read::<T>(state, RUN).unwrap().as_ref(),
        Some(expected)
    );
    assert_eq!(chain[T::FILE], serde_json::to_value(expected).unwrap());
}

/// Check the production refusal for a conflicting publication.
fn assert_rejected<T: Step>(state: &Path, callback: &Receipt<T>, reason: &str) {
    let error = chain_record::write(state, callback).unwrap_err();
    assert_eq!(error.to_string(), reason);
}

/// Check that a consumer caught up to the saved cursor has no duplicate notification.
fn assert_quiet(state: &Path, cursor: u64) {
    let page = lifecycle::page(state, cursor).unwrap();
    assert_eq!(page["next_cursor"], cursor);
    assert_eq!(page["rows"], json!([]));
}

/// A stored refusal survives replay and remains on its original head after writer repair.
#[test]
fn red_queue_receipt_replays_without_becoming_the_repaired_handover() {
    let scratch = tempfile::tempdir().unwrap();
    let writer = scratch.path().join("writer");
    let controller = scratch.path().join("controller");
    register(&writer, false);
    register(&controller, true);

    let old_write = receipt(1, "checked", at(0), checked(RED_HEAD, "stamp-old"));
    let old_vote = receipt(
        1,
        "accepted",
        at(1),
        accepted(&old_write.detail, "run-reviewold"),
    );
    let old_handover = receipt(1, "handed over", at(2), handover(RED_HEAD, at(2)));
    chain_record::write(&writer, &old_write).unwrap();
    chain_record::write(&writer, &old_vote).unwrap();
    chain_record::write(&writer, &old_handover).unwrap();

    let queued = receipt(
        1,
        "queued",
        at(3),
        LandingQueue {
            landing: handover(RED_HEAD, at(3)),
        },
    );
    chain_record::write(&controller, &queued).unwrap();
    let chain = read_chain(&controller, 1, 2);
    assert_seen(&controller, &chain, &queued);

    let mut red = receipt(
        2,
        "refused",
        at(4),
        LandingQueue {
            landing: handover(RED_HEAD, at(4)),
        },
    );
    red.common.reason = Some("merge-run-red".into());
    red.detail.landing.merge_run_id = Some(RED_RUN.into());
    chain_record::write(&controller, &red).unwrap();
    let after_restart = read_chain(&controller, 2, 3);
    assert_seen(&controller, &after_restart, &red);
    assert!(!LandingQueue::GOOD.contains(&red.common.state.as_str()));

    // Replay the stored payload exactly and keep the published cursor fixed.
    let replay = chain_record::read::<LandingQueue>(&controller, RUN)
        .unwrap()
        .unwrap();
    chain_record::write(&controller, &replay).unwrap();
    let attempt_error = "chain receipt needs the next attempt";
    assert_rejected(&controller, &queued, attempt_error);
    let mut changed = red.clone();
    changed.detail.landing.merge_run_id = Some("run-43".into());
    assert_rejected(&controller, &changed, attempt_error);
    changed.common.attempt = 4;
    assert_rejected(&controller, &changed, attempt_error);

    // Attempt 3 would be valid for this file, so each identity change must fail on its own.
    let mut foreign = red.clone();
    foreign.common.attempt = 3;
    for identity in [
        Common {
            batch_id: "batch-other".into(),
            ..foreign.common.clone()
        },
        Common {
            repository: "synthetic/other".into(),
            ..foreign.common.clone()
        },
        Common {
            items: foreign.common.items.iter().rev().cloned().collect(),
            ..foreign.common.clone()
        },
    ] {
        foreign.common = identity;
        assert_rejected(&controller, &foreign, "chain receipt identity changed");
    }
    assert_quiet(&controller, 3);
    assert_seen(&controller, &read_chain(&controller, 0, 3), &red);

    let repaired_write = receipt(
        2,
        "checked",
        at(5),
        checked(REPAIRED_HEAD, "stamp-repaired"),
    );
    chain_record::write(&writer, &repaired_write).unwrap();
    let partially_repaired = read_chain(&writer, 4, 5);
    assert_seen(&writer, &partially_repaired, &repaired_write);
    assert_seen(&writer, &partially_repaired, &old_vote);
    assert_seen(&writer, &partially_repaired, &old_handover);

    let repaired_vote = receipt(
        2,
        "accepted",
        at(6),
        accepted(&repaired_write.detail, "run-reviewnew"),
    );
    let repaired_handover = receipt(2, "handed over", at(7), handover(REPAIRED_HEAD, at(7)));
    chain_record::write(&writer, &repaired_vote).unwrap();
    chain_record::write(&writer, &repaired_handover).unwrap();
    assert_rejected(&writer, &old_write, attempt_error);
    assert_rejected(&writer, &old_vote, attempt_error);
    assert_rejected(&writer, &old_handover, attempt_error);

    let repaired_chain = read_chain(&writer, 5, 7);
    assert_seen(&writer, &repaired_chain, &repaired_write);
    assert_seen(&writer, &repaired_chain, &repaired_vote);
    assert_seen(&writer, &repaired_chain, &repaired_handover);
    assert!(repaired_chain.get(LandingQueue::FILE).is_none());

    // The consumer can hold the fetched writer receipts beside its own refusal.
    for file in [Write::FILE, Vote::FILE, Landing::FILE] {
        chain_record::import(
            &controller,
            RUN,
            "fixture-writer-owner",
            file,
            &repaired_chain[file],
            false,
        )
        .unwrap();
    }
    assert_seen(&controller, &repaired_chain, &repaired_write);
    assert_seen(&controller, &repaired_chain, &repaired_vote);
    assert_seen(&controller, &repaired_chain, &repaired_handover);
    assert_quiet(&controller, 3);
    let controller_chain = read_chain(&controller, 0, 3);
    assert_seen(&controller, &controller_chain, &red);
    assert!(controller_chain.get(Landing::FILE).is_none());
}
