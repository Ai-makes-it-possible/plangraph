#![cfg(unix)]
//! The pool-use block of the flow snapshot: one alert per condition and one opt-in start event.
use serde_json::{json, Value};
use std::time::{Duration, Instant, SystemTime};
use std::{fs, path::Path, process::Command};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn snapshot(pool_use: Value) -> Value {
    let mut snapshot = json!({"pace":1,"budget":2,"ci_failed":0,"ci_total":0,"infra_failed":0,
        "review_age_hours":0,"review_rounds":0,"critical_idle_hours":0,"coding_vm_runs":0,
        "worker_idle":false,"host_drift":false,"closes_recent":0,"closes_previous":0});
    if !pool_use.is_null() {
        snapshot["pool_use"] = pool_use;
    }
    snapshot
}

fn pool(at: u64, used: Value, waiting: u64) -> Value {
    json!({"observed_at":at,"waiting_reviews":waiting,
        "windows":[{"pool":"codex","window":"weekly","used_pct":used,"pace_pct":60.0,
            "reset_at":at + 86_400}]})
}

/// A watchdog tick over `pool_use` with every delivery and the start switch unset.
fn watchdog(dir: &Path, pool_use: Value) -> Command {
    let input = dir.join("input.json");
    fs::write(&input, snapshot(pool_use).to_string()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_flow-watchdog"));
    command
        .env_remove("PLANGRAPH_WATCHDOG_DELIVERY")
        .env_remove("PLANGRAPH_FLOW_PUSH")
        .env_remove("PLANGRAPH_WATCHDOG_PROC_ROOT")
        .env_remove("PLANGRAPH_POOL_START")
        .args([input.to_str().unwrap(), dir.to_str().unwrap()]);
    command
}

/// A start program that records each event and then runs `rest`.
fn recorder(dir: &Path, rest: &str) -> String {
    let script = format!("cat >> \"$0\"; echo >> \"$0\"; {rest}");
    json!(["sh", "-c", script, dir.join("events")]).to_string()
}

fn run(mut command: Command) {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// One tick; `start` names a program that records each event, or leaves the switch unset.
fn tick(dir: &Path, pool_use: Value, start: Option<bool>) {
    let mut command = watchdog(dir, pool_use);
    if let Some(accepts) = start {
        let exit = format!("exit {}", u8::from(!accepts));
        command.env("PLANGRAPH_POOL_START", recorder(dir, &exit));
    }
    run(command);
}

fn alerts(dir: &Path) -> usize {
    let queue = fs::read_to_string(dir.join("queue.json")).unwrap_or_else(|_| "[]".into());
    let queue: Vec<Value> = serde_json::from_str(&queue).unwrap();
    queue
        .iter()
        .filter(|event| event["active"].as_str().unwrap().starts_with("pool-use "))
        .count()
}

fn events(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join("events"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_pool_below_pace_with_waiting_reviews_alerts_once_and_starts_only_when_switched_on() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    tick(dir, pool(now(), json!(20.0), 5), None);
    assert_eq!((alerts(dir), events(dir).len()), (1, 0));
    // A refused start is offered again; an accepted one is not.
    tick(dir, pool(now(), json!(20.0), 5), Some(false));
    tick(dir, pool(now(), json!(21.0), 5), Some(true));
    tick(dir, pool(now(), json!(22.0), 4), Some(true));
    assert_eq!(alerts(dir), 1);
    let events = events(dir);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[1]["kind"], "pool-fill");
    assert_eq!(events[1]["pool"], "codex");
    assert_eq!(events[1]["waiting_reviews"], 5);
    // Missing, old or unknown readings neither clear the alert nor repeat it.
    for unknown in [
        Value::Null,
        pool(now() - 3_600, json!(90.0), 5),
        pool(now(), Value::Null, 5),
    ] {
        tick(dir, unknown, Some(true));
    }
    tick(dir, pool(now(), json!(20.0), 5), Some(true));
    assert_eq!(alerts(dir), 1);
    // After a recovery the next crossing is a new condition.
    tick(dir, pool(now(), json!(50.0), 5), Some(true));
    tick(dir, pool(now(), json!(20.0), 5), Some(true));
    assert_eq!(alerts(dir), 2);
}

#[test]
fn a_window_that_resets_during_the_alert_delivery_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let reset = now() + 5;
    let mut block = pool(now(), json!(20.0), 5);
    block["windows"][0]["reset_at"] = json!(reset);
    let mut command = watchdog(dir, block);
    let slow = format!("cat > /dev/null; while [ $(date +%s) -le {reset} ]; do sleep 0.2; done");
    command
        .env(
            "PLANGRAPH_WATCHDOG_DELIVERY",
            json!(["sh", "-c", slow]).to_string(),
        )
        .env("PLANGRAPH_POOL_START", recorder(dir, "exit 0"));
    run(command);
    assert_eq!((alerts(dir), events(dir).len()), (1, 0));
}

#[test]
fn an_accepted_start_keeps_its_worker_and_is_not_offered_again_whatever_it_prints() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let worker = dir.join("worker");
    let rest = format!(
        "(sleep 1; : > '{}') > /dev/null 2>&1 & head -c 2000000 /dev/zero; exit 0",
        worker.display()
    );
    for _ in 0..2 {
        let mut command = watchdog(dir, pool(now(), json!(20.0), 5));
        command.env("PLANGRAPH_POOL_START", recorder(dir, &rest));
        run(command);
    }
    assert_eq!(events(dir).len(), 1);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !worker.exists() {
        assert!(Instant::now() < deadline, "the started worker was stopped");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_pool_with_an_unknown_reset_or_used_up_window_raises_nothing() {
    let at = now() + 3_600;
    let weekly =
        json!({"pool":"codex","window":"weekly","used_pct":20.0,"pace_pct":60.0,"reset_at":at});
    for other in [
        json!({"pool":"codex","window":"5h","used_pct":null,"pace_pct":60.0,"reset_at":at}),
        json!({"pool":"codex","window":"5h","used_pct":10.0,"pace_pct":60.0,"reset_at":now() - 1}),
        json!({"pool":"codex","window":"5h","used_pct":10.0,"pace_pct":60.0}),
        json!({"pool":"codex","window":"5h","used_pct":100.0,"pace_pct":60.0,"reset_at":at}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let block = json!({"observed_at":now(),"waiting_reviews":5,"windows":[weekly, other]});
        tick(dir.path(), block, Some(true));
        assert_eq!(
            (alerts(dir.path()), events(dir.path()).len()),
            (0, 0),
            "{other}"
        );
    }
}

#[test]
fn a_pool_on_pace_or_without_waiting_reviews_is_quiet() {
    for block in [pool(now(), json!(42.0), 5), pool(now(), json!(20.0), 0)] {
        let dir = tempfile::tempdir().unwrap();
        tick(dir.path(), block, Some(true));
        assert_eq!((alerts(dir.path()), events(dir.path()).len()), (0, 0));
    }
}
