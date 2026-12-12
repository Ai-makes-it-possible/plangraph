use super::*;
use pg_worker_core::run::record::RunRecord;
use pg_worker_core::run::record::Status;

const PR: &str = "https://forge/p/1";

fn start(state: &Path) -> Value {
    let mut record = json!({
        "role": "implement", "host": "fixture", "run_id": "run-native",
        "run_kind": "native-codex", "item_keys": ["p:WORK", "p:SECOND"], "status": "running"
    });
    let locked = initial(
        state,
        &json!({"batch_key":"p:BATCH", "pr":PR}),
        "fixture",
        &mut record,
    )
    .unwrap_or_else(|_| panic!("initial admission failed"));
    let record = crate::runs::create(state, "run-native", "fixture", record, Status::Running)
        .ok()
        .unwrap()
        .to_value();
    drop(locked);
    record
}

fn fix(state: &Path, record: &mut Value, evidence: Evidence<'_>) -> Result<(), (i32, String)> {
    reserve(state, record, evidence, |record| {
        RunRecord::read(state, "run-native")
            .and_then(|mut saved| {
                for (key, value) in record.as_object().unwrap() {
                    saved.set(key, value.clone());
                }
                saved.save()
            })
            .map_err(|error| error.to_string())
    })
}

#[test]
fn native_fast_check_and_review_turns_share_the_batch_stall_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let mut record = start(state);
    for reason in [
        Evidence::FastCheck("AFFECTED rc=1 batches=1 failed=1"),
        Evidence::FastCheck("AFFECTED rc=1 batches=1 failed=1"),
        Evidence::Review("MED src/lib.rs:1 - fixture finding"),
    ] {
        fix(state, &mut record, reason).unwrap();
    }
    let rounds = crate::round_progress::round_history(state, "p:BATCH")
        .ok()
        .unwrap();
    assert_eq!(rounds.len(), 3);
    for (index, reason) in ["fast_check", "fast_check", "review_finding"]
        .iter()
        .enumerate()
    {
        assert_eq!(rounds[index]["writer_round"], index + 1);
        assert_eq!(rounds[index]["round_cause"], *reason);
    }
    assert_eq!(rounds[0]["round_failing_checks"], 1);
    assert_eq!(
        fix(state, &mut record, Evidence::FastCheck("failure"))
            .unwrap_err()
            .1,
        "round_replan_pending"
    );
    assert_eq!(
        crate::round_replan::stall_status(state, "p:BATCH", PR, 1).ok(),
        Some(Some(false))
    );
}

#[test]
fn native_turn_nine_is_refused_even_when_every_turn_makes_progress() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let mut record = start(state);
    for won in [128, 64, 32, 16, 8, 4, 2, 1] {
        fix(
            state,
            &mut record,
            Evidence::FastCheck(&format!("AFFECTED rc=1 batches=128 failed={won}")),
        )
        .unwrap();
    }
    assert_eq!(
        fix(state, &mut record, Evidence::Review("MED fixture"))
            .unwrap_err()
            .1,
        "round_cap"
    );
}
