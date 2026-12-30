use super::{
    refresh_incident_ownership, run_checks, run_checks_with, CheckState, RedCoverage, RunReport,
    Runtime, INCIDENT_OWNERS,
};
use crate::oversight::{
    checks::{self, Observation},
    clock::FakeClock,
    config::{fixture_config, Config, OWNER, RUNNER_PERIOD},
    finding::{Severity, Signal},
    inbox::{read_json, write_json, Store},
    probe_fake::FakeProbe,
};
use serde_json::{json, Value};
use std::{fs, path::Path, sync::Arc, time::Duration};

/// Run a scheduled or forced health check with a fixture response.
fn health_runtime(store: &Store, config: Config, body: Option<&str>) -> Arc<Runtime> {
    let mut probe = FakeProbe::default();
    if let Some(body) = body {
        probe
            .http
            .insert("v1/health".into(), body.as_bytes().into());
    }
    Arc::new(Runtime {
        config,
        env: Default::default(),
        home: store.root.clone(),
        host: "fixture".into(),
        roles: ["keeper".into()].into(),
        probe: Arc::new(probe),
    })
}

fn run_health(
    store: &Store,
    config: Config,
    now: i64,
    body: Option<&str>,
    forced: Option<&str>,
) -> Value {
    serde_json::to_value(
        run_checks(
            &FakeClock(now),
            health_runtime(store, config, body),
            store,
            forced,
            Duration::from_secs(1),
        )
        .unwrap(),
    )
    .unwrap()
}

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
    )
}

fn seed_mature_checkpoint(path: &Path, at: i64, period: i64) {
    write_json(path, &json!({
        "last_run": at, "blind": 0, "data": null,
        "red_coverage": {"last_red": at, "period": period, "covered_seconds": 86_400, "unowned": true}
    })).unwrap();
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
        let broken = broken.expect("a failed save must leave a durable coverage break");
        assert!(broken.errors["keeper.health"].contains(CHECKPOINT_FAULT));
    }
}

/// A disabled check's damaged checkpoint must not stop the active check or heartbeat.
#[test]
fn malformed_disabled_checkpoint_leaves_the_scheduled_pass_running() {
    let home = tempfile::tempdir().unwrap();
    let store = Store::new(home.path());
    let state_dir = store.root.join("state");
    fs::create_dir(&state_dir).unwrap();
    fs::write(state_dir.join("disk.free.json"), b"{unfinished").unwrap();
    let mut config = fixture_config("disk.free", 0, "").unwrap();
    config
        .check
        .extend(fixture_config("keeper.health", 3600, "").unwrap().check);

    let report = run_health(
        &store,
        config,
        100_000,
        Some(r#"{"status":"failed"}"#),
        None,
    );
    assert_eq!(report["checked"], 1);
    assert!(report["deletion_candidates"].is_null());
    assert!(report["errors"]["disk.free"]
        .as_str()
        .unwrap()
        .contains("inactive checkpoint cleanup failed"));
    let heartbeat: Value = read_json(&store.root.join("heartbeat.json"))
        .unwrap()
        .unwrap();
    assert_eq!(
        heartbeat["at"],
        json!(crate::oversight::clock::timestamp(100_000))
    );
    assert!(heartbeat["checks"].get("disk.free").is_none());
    let inbox = store.read().unwrap();
    assert!(inbox
        .list("overseer", 100_000)
        .iter()
        .any(|row| row.check == "keeper.health" && row.is_open()));
    let checkpoint: Value = read_json(&state_dir.join("keeper.health.json"))
        .unwrap()
        .unwrap();
    assert_eq!(checkpoint["red_coverage"]["covered_seconds"], 0);
}

/// Credit only covered scheduled time, including after restart and legacy checkpoints.
#[test]
fn only_covered_unowned_red_checks_are_deletion_candidates() {
    let home = tempfile::tempdir().unwrap();
    let store = Store::new(home.path());
    let check = "keeper.health";
    let period = 3600;
    let run = |config, now, body, forced| run_health(&store, config, now, body, forced);
    let run_unowned = |now, body, forced| {
        run(
            fixture_config(check, period, "").unwrap(),
            now,
            body,
            forced,
        )
    };
    let red = Some(r#"{"status":"failed"}"#);
    let beat = period + RUNNER_PERIOD;
    let start = 1000;
    let checkpoint = store.root.join("state/keeper.health.json");
    let coverage = || read_json::<Value>(&checkpoint).unwrap().unwrap()["red_coverage"].clone();
    for hour in 0..24 {
        let report = run_unowned(start + hour * beat, red, None);
        assert_eq!(report["checked"], 1);
        assert!(report["deletion_candidates"].is_null());
        assert_eq!(coverage()["covered_seconds"], hour * period);
    }
    let threshold = start + 24 * beat;
    let report = run_unowned(threshold, red, None);
    let candidate = json!([{"check": check, "last_red": threshold, "covered_seconds": 86_400}]);
    assert_eq!(report["deletion_candidates"], candidate);
    let ledger = fs::read_to_string(store.root.join("runs.jsonl")).unwrap();
    let last: Value = serde_json::from_str(ledger.lines().last().unwrap()).unwrap();
    assert_eq!(last["deletion_candidates"], candidate);

    let owned = run(
        fixture_config(check, period, OWNER).unwrap(),
        threshold + 1,
        red,
        None,
    );
    assert_eq!(owned["checked"], 0);
    assert!(owned["deletion_candidates"].is_null());
    let forced = run_unowned(threshold + period, red, Some(check));
    assert!(forced["deletion_candidates"].is_null());
    assert_eq!(coverage()["last_red"], threshold);
    assert_eq!(
        run_unowned(threshold + beat, red, None)["deletion_candidates"],
        candidate
    );
    assert!(run_unowned(threshold + beat + 1, red, None)["deletion_candidates"].is_null());
    let late = threshold + 2 * period;
    run_unowned(late, red, None);
    assert_eq!(coverage()["covered_seconds"], 0);

    let mut at = late;
    for result in [
        None,
        Some(r#"{"status":"ok","schema_version":0}"#),
        Some(r#"{"status":"ok"}"#),
    ] {
        at += period;
        run_unowned(at, red, None);
        assert_eq!(coverage()["covered_seconds"], period);
        at += period;
        run_unowned(at, result, None);
        assert!(coverage().is_null());
        at += period;
        run_unowned(at, red, None);
        assert_eq!(coverage()["covered_seconds"], 0);
    }

    run_unowned(at - 1, red, None);
    assert_eq!(coverage()["covered_seconds"], 0);
    run_unowned(at + period, red, None);
    assert_eq!(coverage()["covered_seconds"], period);
    let longer = fixture_config(check, 2 * period, "").unwrap();
    assert_eq!(run(longer, at + period + 1, red, None)["checked"], 0);
    assert!(coverage().is_null());
    let mut legacy = read_json::<Value>(&checkpoint).unwrap().unwrap();
    legacy.as_object_mut().unwrap().remove("red_coverage");
    write_json(&checkpoint, &legacy).unwrap();
    run_unowned(at + 2 * period, red, None);
    assert_eq!(coverage()["covered_seconds"], 0);
    run_unowned(at + 3 * period, red, None);
    assert_eq!(coverage()["covered_seconds"], period);
    run_unowned(at + 4 * period, red, Some(check));
    run_unowned(at + 4 * period - 1, red, None);
    assert_eq!(coverage()["covered_seconds"], 0);
}

/// A disabled interval and a forced green sample both invalidate an otherwise fresh red checkpoint.
#[test]
fn disabling_or_forcing_green_breaks_mature_red_coverage() {
    let home = tempfile::tempdir().unwrap();
    let store = Store::new(home.path());
    let check = "keeper.health";
    let period = 3600;
    let at = 100_000;
    let path = store.root.join("state/keeper.health.json");
    let enabled = || fixture_config(check, period, "").unwrap();
    let red = Some(r#"{"status":"failed"}"#);
    for (config, forced) in [
        (fixture_config(check, 0, "").unwrap(), None),
        (enabled(), Some(check)),
    ] {
        write_json(&path, &json!({
            "last_run": at, "blind": 0, "data": null,
            "red_coverage": {"last_red": at, "period": period, "covered_seconds": 86400, "unowned": true}
        })).unwrap();
        assert!(
            run_health(&store, config, at + 1, Some(r#"{"status":"ok"}"#), forced)
                ["deletion_candidates"]
                .is_null()
        );
        let saved: Value = read_json(&path).unwrap().unwrap();
        assert!(saved["red_coverage"].is_null());
        let early = run_health(&store, enabled(), at + 2, red, None);
        assert_eq!(early["checked"], 0);
        assert!(early["deletion_candidates"].is_null());
        run_health(&store, enabled(), at + period + 1, red, None);
        let resampled: Value = read_json(&path).unwrap().unwrap();
        assert_eq!(resampled["red_coverage"]["covered_seconds"], 0);
    }
}

/// Restore removed or inapplicable checks without reusing their mature checkpoints.
#[test]
fn removed_or_inapplicable_checks_restart_red_coverage() {
    let check = "keeper.health";
    let period = 3600;
    let at = 100_000;
    let enabled = || fixture_config(check, period, "").unwrap();
    let red = Some(r#"{"status":"failed"}"#);
    for removed in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let path = store.root.join("state/keeper.health.json");
        let mature = json!({
            "last_run": at, "blind": 0, "data": null,
            "red_coverage": {"last_red": at, "period": period, "covered_seconds": 86400, "unowned": true}
        });
        write_json(&path, &mature).unwrap();
        assert!(run_health(&store, enabled(), at + 1, red, None)["deletion_candidates"].is_array());
        let mut inactive = enabled();
        if removed {
            inactive.check.clear();
        } else {
            inactive.check[0].hosts = vec!["worker".into()];
        }
        assert!(run_health(&store, inactive, at + 2, red, None)["deletion_candidates"].is_null());
        let saved: Value = read_json(&path).unwrap().unwrap();
        assert!(saved["red_coverage"].is_null());
        // A stale copy of the checkpoint cannot cross a recorded inactive pass.
        write_json(&path, &mature).unwrap();
        let restored = run_health(&store, enabled(), at + 3, red, None);
        assert_eq!(restored["checked"], 0);
        assert!(restored["deletion_candidates"].is_null());
        run_health(&store, enabled(), at + period, red, None);
        let saved: Value = read_json(&path).unwrap().unwrap();
        assert_eq!(saved["red_coverage"]["covered_seconds"], 0);
    }
}

/// Keep the historical key, but only a live item's unmatched opening can suppress a candidate.
#[test]
fn a_closed_incident_is_history_and_no_longer_owns_red_coverage() {
    let id = checks::always_failing::ID;
    let config = fixture_config(id, 3600, "").unwrap();
    let check = &config.check[0];
    let mut signal = Signal::new("fixture", Severity::Warn, "fixture failure");
    signal.evidence = json!({"item": "fixture:OLD"});
    let mut observation = Observation {
        signals: vec![signal],
        data: Value::Null,
        complete: true,
        blind: None,
    };
    assert_eq!(RedCoverage::qualifies(check, &observation), None);

    let mut probe = FakeProbe::default();
    let prior = RedCoverage {
        last_red: 86_400,
        period: 3600,
        covered_seconds: 86_400,
        unowned: false,
    };
    let started = json!({"text":"Always failing fixture on fixture-host:\nStarted"});
    let ended = json!({"text":"Always failing ended fixture on fixture-host:\nRecovered"});
    let other = json!({"text":"Always failing another subject on fixture-host:"});
    for (state, incidents, owner) in [
        (
            "open",
            vec![started.clone(), other.clone()],
            json!("fixture:OLD"),
        ),
        ("done", vec![started.clone()], Value::Null),
        (
            "open",
            vec![started.clone(), ended.clone(), other],
            Value::Null,
        ),
        ("open", vec![ended, started], json!("fixture:OLD")),
        ("open", Vec::new(), Value::Null),
    ] {
        probe.http.insert(
            INCIDENT_OWNERS.into(),
            json!({"items": [{"key":"fixture:OLD", "state":state, "incidents":incidents}]})
                .to_string()
                .into_bytes(),
        );
        refresh_incident_ownership(&probe, id, "fixture-host", &mut observation);
        assert_eq!(observation.signals[0].evidence["item"], "fixture:OLD");
        assert_eq!(observation.signals[0].evidence["current_item"], owner);
        let checkpoint = CheckState {
            red_coverage: RedCoverage::observe(Some(&prior), check, 90_000, &observation),
            ..CheckState::default()
        };
        assert_eq!(
            checkpoint.deletion_candidate(check, 90_000).is_some(),
            owner.is_null()
        );
    }

    observation.signals[0].evidence = json!({"item": "fixture:OLD"});
    refresh_incident_ownership(&FakeProbe::default(), id, "fixture-host", &mut observation);
    assert_eq!(
        observation.blind.as_deref(),
        Some("current incident ownership unavailable")
    );
    assert!(RedCoverage::observe(Some(&prior), check, 90_000, &observation).is_none());
}
