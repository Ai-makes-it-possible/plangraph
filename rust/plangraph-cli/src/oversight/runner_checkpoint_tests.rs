use super::coverage_tests::{health_runtime, run_health};
use super::{run_checks_with, RunReport};
use crate::oversight::{
    clock::FakeClock,
    config::{fixture_config, Config},
    inbox::{read_json, write_json, Store},
    probe_fake::FakeProbe,
};
use serde_json::{json, Value};
use std::{cell::Cell, fs, panic::AssertUnwindSafe, path::Path, sync::Arc, time::Duration};

const CHECKPOINT_FAULT: &str = "fixture checkpoint write failed";

fn run_with_checkpoint_fault(
    store: &Store,
    config: Config,
    now: i64,
    body: Option<&str>,
    failed: &Path,
) -> Result<RunReport, String> {
    run_checks_with(
        &FakeClock(now),
        health_runtime(store, config, body),
        store,
        None,
        Duration::from_secs(1),
        |path, state| {
            if path == failed {
                return Err(CHECKPOINT_FAULT.into());
            }
            write_json(path, state)
        },
        write_json,
    )
}

fn seed_mature_checkpoint(path: &Path, at: i64, period: i64) {
    write_json(path, &json!({
        "last_run": at, "blind": 0, "data": null,
        "red_coverage": {"last_red": at, "period": period, "covered_seconds": 86_400, "unowned": true}
    })).unwrap();
}

#[test]
fn heartbeat_write_failure_preserves_check_results() {
    let at = 100_000;
    let period = 3600;
    let now = at + period;
    let fault = "fixture heartbeat replacement failed";
    for (body, permanent_fault) in [
        (r#"{"status":"ok"}"#, true),
        (r#"{"status":"failed"}"#, true),
        (r#"{"status":"failed"}"#, false),
    ] {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let path = store.root.join("state/keeper.health.json");
        let heartbeat_path = store.root.join("heartbeat.json");
        let mut config = fixture_config("keeper.health", period, "").unwrap();
        config
            .check
            .extend(fixture_config("oversight.unit", period, "").unwrap().check);
        run_health(
            &store,
            fixture_config("keeper.health", period, "").unwrap(),
            at,
            Some(body),
            None,
        );
        seed_mature_checkpoint(&path, at, period);

        let failed_once = Cell::new(false);
        let outcome = run_checks_with(
            &FakeClock(now),
            health_runtime(&store, config, Some(body)),
            &store,
            None,
            Duration::from_secs(1),
            write_json,
            |path, heartbeat| {
                if !failed_once.replace(true) || permanent_fault {
                    return Err(fault.into());
                }
                write_json(path, heartbeat)
            },
        );
        assert_eq!(outcome.err().as_deref(), permanent_fault.then_some(fault));
        let checkpoint: Value = read_json(&path).unwrap().unwrap();
        assert_eq!(checkpoint["last_run"], now, "health body: {body}");
        if body.contains("failed") {
            assert_eq!(checkpoint["red_coverage"]["covered_seconds"], 0);
        } else {
            assert!(checkpoint["red_coverage"].is_null());
        }
        let other: Value = read_json(&store.root.join("state/oversight.unit.json"))
            .unwrap()
            .unwrap();
        assert_eq!(other["last_run"], now);
        assert!(store
            .read()
            .unwrap()
            .list("overseer", now)
            .iter()
            .any(|row| row.check == "oversight.blind"
                && row.evidence["check"] == "oversight.unit"
                && row.is_open()));
        let heartbeat: Value = read_json(&heartbeat_path).unwrap().unwrap();
        let expected_heartbeat = if permanent_fault { at } else { now };
        assert_eq!(heartbeat["at"], json!(super::timestamp(expected_heartbeat)));
        let ledger = fs::read_to_string(store.root.join("runs.jsonl")).unwrap();
        let last: Value = serde_json::from_str(ledger.lines().last().unwrap()).unwrap();
        assert_eq!(last["at"], json!(super::timestamp(now)));
        assert_eq!(last["checked"], 2);
        assert_eq!(last["blind"], 1);
        assert!(last["errors"]["heartbeat"]
            .as_str()
            .unwrap()
            .contains(fault));
        assert!(last["deletion_candidates"].is_null());
    }
}

#[test]
fn interrupted_evaluation_leaves_a_coverage_fence_before_the_first_probe() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path());
    let path = store.root.join("state/keeper.health.json");
    let (at, period) = (100_000, 3600);
    seed_mature_checkpoint(&path, at, period);
    let mut config = fixture_config("keeper.health", period, "").unwrap();
    config
        .check
        .extend(fixture_config("oversight.unit", period, "").unwrap().check);
    let probe = Arc::new(FakeProbe {
        http: [("v1/health".into(), br#"{"status":"ok"}"#.to_vec())].into(),
        ..Default::default()
    });
    let mut runtime = health_runtime(&store, config, None);
    Arc::get_mut(&mut runtime).unwrap().probe = probe.clone();

    let interrupted = std::panic::catch_unwind(AssertUnwindSafe(|| {
        run_checks_with(
            &FakeClock(at + period),
            runtime,
            &store,
            None,
            Duration::from_secs(1),
            |checkpoint, state| {
                assert_eq!(checkpoint, path);
                assert!(state.red_coverage.is_none());
                assert!(!probe.limits.lock().unwrap().is_empty());
                panic!("fixture interruption before checkpoint publication");
            },
            |path, heartbeat| {
                assert!(probe.limits.lock().unwrap().is_empty());
                assert!(heartbeat.pending_coverage_writes.contains("keeper.health"));
                write_json(path, heartbeat)
            },
        )
    }));
    assert!(
        matches!(interrupted, Err(ref panic) if panic.downcast_ref::<&str>() == Some(&"fixture interruption before checkpoint publication"))
    );
    let untouched: Value = read_json(&path).unwrap().unwrap();
    assert_eq!(untouched["red_coverage"]["covered_seconds"], 86_400);

    let retry = run_health(
        &store,
        fixture_config("keeper.health", period, "").unwrap(),
        at + period + 1,
        Some(r#"{"status":"failed"}"#),
        None,
    );
    assert!(retry["deletion_candidates"].is_null());
    let saved: Value = read_json(&path).unwrap().unwrap();
    assert_eq!(saved["red_coverage"]["covered_seconds"], 0);
}

#[test]
fn incomplete_host_load_diagnostic_clears_coverage_without_advancing_schedule() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path());
    let (at, period) = (100_000, 3600);
    let path = store.root.join("state/host.load.json");
    seed_mature_checkpoint(&path, at, period);
    let config = || fixture_config("host.load", period, "").unwrap();
    let diagnostic = run_health(&store, config(), at + 1, None, Some("host.load"));
    assert_eq!(diagnostic["checked"], 1);
    let saved: Value = read_json(&path).unwrap().unwrap();
    assert_eq!(saved["last_run"], at);
    assert!(saved["data"].is_null());
    assert!(saved["red_coverage"].is_null());
    assert!(store.read().unwrap().list("overseer", at + 1).is_empty());

    let next = run_health(&store, config(), at + 2, None, None);
    assert_eq!(next["checked"], 0);
    assert!(next["deletion_candidates"].is_null());
}

#[test]
fn checkpoint_write_failure_on_not_due_check_leaves_scheduled_pass_running() {
    let home = tempfile::tempdir().unwrap();
    let store = Store::new(home.path());
    let at = 100_000;
    let period = 3600;
    let path = store.root.join("state/disk.free.json");
    seed_mature_checkpoint(&path, at, period);
    let mut config = fixture_config("disk.free", period * 2, "").unwrap();
    config
        .check
        .extend(fixture_config("keeper.health", period, "").unwrap().check);

    let report = run_with_checkpoint_fault(
        &store,
        config,
        at + 1,
        Some(r#"{"status":"failed"}"#),
        &path,
    )
    .expect("a checkpoint reset must not abort the scheduled pass");
    assert_eq!(report.checked, 1);
    assert!(report.errors["disk.free"].contains(CHECKPOINT_FAULT));
    assert!(report.deletion_candidates.is_empty());
    let heartbeat: Value = read_json(&store.root.join("heartbeat.json"))
        .unwrap()
        .unwrap();
    assert_eq!(heartbeat["at"], json!(super::timestamp(at + 1)));
    assert!(store
        .read()
        .unwrap()
        .list("overseer", at + 1)
        .iter()
        .any(|row| row.check == "keeper.health" && row.is_open()));
    let ledger = fs::read_to_string(store.root.join("runs.jsonl")).unwrap();
    let last: Value = serde_json::from_str(ledger.lines().last().unwrap()).unwrap();
    assert_eq!(last["checked"], 1);

    // Reverting the period makes the surviving checkpoint look fresh again.
    let stale: Value = read_json(&path).unwrap().unwrap();
    assert_eq!(stale["red_coverage"]["covered_seconds"], 86_400);
    let restored = fixture_config("disk.free", period, "").unwrap();
    let report = run_health(&store, restored, at + 2, None, None);
    assert_eq!(report["checked"], 0);
    assert!(report["deletion_candidates"].is_null());
}

#[test]
fn checkpoint_write_failure_on_break_prevents_red_retry_credit() {
    let period = 3600;
    let at = 100_000;
    let config = || fixture_config("keeper.health", period, "").unwrap();
    for body in [Some(r#"{"status":"ok"}"#), None] {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let path = store.root.join("state/keeper.health.json");
        seed_mature_checkpoint(&path, at, period);

        let broken = run_with_checkpoint_fault(&store, config(), at + period, body, &path);
        let stale: Value = read_json(&path).unwrap().unwrap();
        assert_eq!(stale["red_coverage"]["covered_seconds"], 86_400);
        let heartbeat: Value = read_json(&store.root.join("heartbeat.json"))
            .unwrap()
            .unwrap();
        assert_eq!(heartbeat["checks"]["keeper.health"]["ok"], false);
        let retry = run_health(
            &store,
            config(),
            at + period + 1,
            Some(r#"{"status":"failed"}"#),
            None,
        );
        assert_eq!(retry["checked"], 1);
        assert!(retry["deletion_candidates"].is_null(), "{retry}");
        let resampled: Value = read_json(&path).unwrap().unwrap();
        assert_eq!(resampled["red_coverage"]["covered_seconds"], 0);
        assert_eq!(
            broken.err().as_deref(),
            Some("active oversight checkpoint could not be saved or fenced")
        );
        let ledger = fs::read_to_string(store.root.join("runs.jsonl")).unwrap();
        let broken: Value = serde_json::from_str(ledger.lines().next().unwrap()).unwrap();
        assert_eq!(broken["blind"], 1);
        assert!(broken["errors"]["keeper.health"]
            .as_str()
            .unwrap()
            .contains(CHECKPOINT_FAULT));
    }
}
