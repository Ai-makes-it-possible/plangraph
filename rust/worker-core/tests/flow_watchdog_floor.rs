//! The leg floor rule on a fixture, and the two times every watchdog alert carries.
#![cfg(unix)]

use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

/// 2026-12-23T10:00:00Z, the time of the made-up snapshot.
const AT: u64 = 1_798_020_000;

/// A snapshot in which no rule fires.
fn clean() -> Value {
    json!({"collected_at":AT,"pace":66,"budget":66,"ci_failed":1,"ci_total":10,
        "infra_failed":0,"review_age_hours":24,"review_rounds":3,"critical_idle_hours":12,
        "coding_vm_runs":0,"worker_idle":true,"host_drift":false,
        "closes_recent":4,"closes_previous":4,
        "leg_keys":["fixture/one","fixture/two","fixture/three"],"leg_state":[]})
}

/// One leg-state observation, `age` seconds before the snapshot.
fn leg(name: &str, age: u64, status: u16, reset_in: Option<i64>) -> Value {
    json!({"leg":name,"account":null,"combo":null,"observed_at":AT - age,"status":status,
        "reset_at":reset_in.map(|in_s| AT as i64 + in_s),"source":"provider-response"})
}

/// Run one tick and return the queued alert lines.
fn tick(snapshot: &Value, dir: &Path) -> Vec<String> {
    fs::write(dir.join("input.json"), snapshot.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_flow-watchdog"))
        .arg(dir.join("input.json"))
        .arg(dir)
        .env_remove("PLANGRAPH_WATCHDOG_DELIVERY")
        .env_remove("PLANGRAPH_FLOW_PUSH")
        .env_remove("PLANGRAPH_TURN_BUDGET_STATE_DIR")
        .env_remove("PLANGRAPH_WATCHDOG_PROC_ROOT")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let queue = fs::read(dir.join("queue.json")).unwrap_or_else(|_| b"[]".to_vec());
    let queue: Vec<Value> = serde_json::from_slice(&queue).unwrap();
    queue
        .iter()
        .map(|event| event["message"].as_str().unwrap().to_owned())
        .collect()
}

/// The leg floor on a seeded fault.
#[test]
fn fewer_usable_legs_than_the_floor_alerts_once_with_both_times() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = clean();
    // One leg down is inside the floor of two usable legs.
    s["leg_state"] = json!([leg("fixture/one", 7200, 429, Some(3600))]);
    assert_eq!(tick(&s, dir.path()), Vec::<String>::new());

    s["leg_state"] = json!([
        leg("fixture/one", 7200, 429, Some(3600)),
        leg("fixture/two", 600, 503, Some(1800)),
    ]);
    // Without the list of watched legs the two observed ones are not taken for all of them.
    let mut unnamed = s.clone();
    unnamed.as_object_mut().unwrap().remove("leg_keys");
    assert_eq!(tick(&unnamed, dir.path()), Vec::<String>::new());

    let before = chrono::Utc::now().timestamp();
    let lines = tick(&s, dir.path());
    let after = chrono::Utc::now().timestamp();
    let noticed = lines[0].split_once(" noticed_at=").expect(&lines[0]).1;
    let noticed = chrono::DateTime::parse_from_rfc3339(noticed).unwrap();
    assert!(
        (before..=after).contains(&noticed.timestamp()),
        "noticed_at is the time of the run: {}",
        lines[0]
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    let expected = "FLOW-WATCHDOG: leg-floor usable=1 floor=2 \
        down=\"fixture/one\",\"fixture/two\" stalled_at=2026-12-23T09:50:00Z noticed_at=";
    assert!(lines[0].starts_with(expected), "{}", lines[0]);

    // A repeated tick and a tick without the observation queue nothing and clear nothing.
    assert_eq!(tick(&s, dir.path()).len(), 1);
    let mut blind = clean();
    blind.as_object_mut().unwrap().remove("leg_state");
    assert_eq!(tick(&blind, dir.path()).len(), 1);
    assert_eq!(
        fs::read_to_string(dir.path().join("active")).unwrap(),
        "leg-floor"
    );
}

/// What does not count as down.
#[test]
fn an_elapsed_limit_a_serving_leg_and_a_recovered_booking_are_usable() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = clean();
    let mut serving = leg("fixture/two", 60, 503, None);
    serving["source"] = "probe_failed_leg_serving".into();
    let mut recovered = leg("fixture/three", 60, 429, Some(3600));
    recovered["source"] = "recovered-provider-response".into();
    let mut second_account = leg("fixture/one", 30, 200, None);
    second_account["account"] = "spare".into();
    s["leg_state"] = json!([
        leg("fixture/one", 7200, 429, Some(3600)),
        second_account,
        leg("fixture/two", 7200, 429, Some(-60)),
        serving,
        recovered,
    ]);
    assert_eq!(tick(&s, dir.path()), Vec::<String>::new());
}

/// Where stalled_at comes from.
#[test]
fn a_measured_age_dates_the_stall_and_an_unmeasured_one_dates_from_the_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = clean();
    s["review_age_hours"] = 30.into();
    s["lapsed_leases"] =
        json!([{"item":"demo:A","owner":"build","age_minutes":45,"open_lane":true}]);
    let lines = tick(&s, dir.path());
    assert!(lines[0].starts_with("FLOW-WATCHDOG: review-age stalled_at=2026-12-22T04:00:00Z "));
    assert!(
        lines[1].contains(" stalled_at=2026-12-23T09:15:00Z noticed_at=20"),
        "{lines:?}"
    );

    let dir = tempfile::tempdir().unwrap();
    let mut s = clean();
    s["host_drift"] = true.into();
    let lines = tick(&s, dir.path());
    assert!(
        lines[0]
            .starts_with("FLOW-WATCHDOG: host-drift stalled_at=2026-12-23T10:00:00Z noticed_at="),
        "{lines:?}"
    );
}
