//! A replay of two made-up hosts through the `host.load` view.

use super::observe;
use pg_worker_core::host_load::{Counters, Process};
use serde_json::Value;
use std::collections::BTreeMap;

/// One made-up reading with a compiler process and a unit.
fn counters(uptime: f64, created: u64, rustc_ticks: u64, restarts: u64) -> Counters {
    Counters {
        boot_id: Some("boot-a".into()),
        uptime_s: Some(uptime),
        ticks_per_s: 100,
        created: Some(created),
        busy_ticks: Some(rustc_ticks),
        processes: Some(vec![Process {
            pid: 7,
            start: 1,
            ticks: rustc_ticks,
            group: "build".into(),
        }]),
        processes_partial: false,
        restarts: Some(BTreeMap::from([("user/poller.service".into(), restarts)])),
        restarts_error: None,
    }
}

/// Window `n`: host `builder` burns two processors, host `poller` starts 20 tasks a second
/// while its unit restarts three times.
fn readings(n: u64) -> Vec<(String, Option<Counters>)> {
    let uptime = 1000.0 + 60.0 * n as f64;
    vec![
        (
            "builder".into(),
            Some(counters(uptime, 100 + 60 * n, 12_000 * n, 0)),
        ),
        (
            "poller".into(),
            Some(counters(uptime, 100 + 1_200 * n, 60 * n, 3 * n)),
        ),
    ]
}

/// The finding keys of a pass.
fn keys(observation: &super::Observation) -> Vec<String> {
    observation
        .signals
        .iter()
        .filter_map(|s| s.key.clone())
        .collect()
}

/// The replay of the done criterion.
#[test]
fn the_view_separates_hosts_and_groups_and_warns_after_two_hot_windows() {
    let first = observe(&Value::Null, readings(0));
    let second = observe(&first.data, readings(1));
    let third = observe(&second.data, readings(2));

    let hosts = &third.data["hosts"];
    assert_eq!(hosts["builder"]["cpu_cores"]["build"], 2.0);
    assert_eq!(hosts["builder"]["creations_per_s"], 1.0);
    assert_eq!(hosts["poller"]["creations_per_s"], 20.0);
    assert_eq!(hosts["poller"]["restarting_units"], 1);
    assert_eq!(hosts["poller"]["restarts"]["user/poller.service"], 3);
    assert!(keys(&second).is_empty(), "one window is not a pattern");
    assert_eq!(
        keys(&third),
        [
            "host.load:poller:churn",
            "host.load:poller:restarts:user/poller.service"
        ]
    );
    assert!(third.complete && third.blind.is_none());
}

/// A missing measure is neither zero nor recovery.
#[test]
fn a_missing_counter_is_unavailable_and_clears_no_warning() {
    let mut state = Value::Null;
    for n in 0..3 {
        state = observe(&state, readings(n)).data;
    }
    let mut blind = readings(3);
    blind[1].1 = None;
    let lost = observe(&state, blind);
    assert_eq!(
        lost.data["hosts"]["poller"]["unavailable"]["host"],
        "no reading"
    );
    assert!(!lost.complete);
    assert!(lost.blind.unwrap().contains("poller"));

    // The counter alone is gone: the open warning stays, without a rate made up for it.
    let mut partial = readings(4);
    partial[1].1.as_mut().unwrap().created = None;
    let partial = observe(&state, partial);
    assert_eq!(
        partial.data["hosts"]["poller"]["creations_per_s"],
        Value::Null
    );
    assert_eq!(
        partial.data["hosts"]["poller"]["unavailable"]["creations"],
        "task counter not readable"
    );
    assert!(!partial.complete && partial.blind.is_none());
}

/// Counters that went back give no rate.
#[test]
fn a_counter_reset_or_reboot_makes_no_spike() {
    let mut state = Value::Null;
    for n in 0..3 {
        state = observe(&state, readings(n)).data;
    }
    let mut reset = readings(3);
    reset[1].1.as_mut().unwrap().created = Some(5);
    let after = observe(&state, reset);
    assert_eq!(
        after.data["hosts"]["poller"]["creations_per_s"],
        Value::Null
    );
    assert!(!keys(&after).contains(&"host.load:poller:churn".to_owned()));

    let mut rebooted = readings(4);
    rebooted[1].1 = Some(Counters {
        boot_id: Some("boot-b".into()),
        ..counters(30.0, 90_000, 1, 0)
    });
    let after = observe(&after.data, rebooted);
    assert_eq!(
        after.data["hosts"]["poller"]["unavailable"]["creations"],
        "reboot"
    );
    assert!(keys(&after).is_empty() && !after.complete);
}

/// The poller's window `n` with `per_window` restarts.
fn poller(n: u64, per_window: u64) -> Vec<(String, Option<Counters>)> {
    let uptime = 1000.0 + 60.0 * n as f64;
    let reading = counters(uptime, 100 + 60 * n, 60 * n, per_window * n);
    vec![("poller".into(), Some(reading))]
}

/// Three restarts in each of two windows that were both watched.
#[test]
fn two_restarts_or_a_missed_window_open_no_warning() {
    let mut state = Value::Null;
    for n in 0..3 {
        let pass = observe(&state, poller(n, 2));
        assert!(keys(&pass).is_empty());
        state = pass.data;
    }
    let mut state = observe(&Value::Null, poller(0, 3)).data;
    state = observe(&state, poller(1, 3)).data;
    state = observe(&state, vec![("poller".into(), None)]).data;
    let back = observe(&state, poller(3, 3));
    assert!(keys(&back).is_empty(), "the gap was not watched");
    let next = observe(&back.data, poller(4, 3));
    assert!(keys(&next).is_empty(), "one window after the gap");
    // So is a reading that came far too late.
    let late = observe(&next.data, poller(40, 3));
    assert!(keys(&late).is_empty());
}

/// A counter that went back says nothing, also after another host delayed the clearing.
#[test]
fn an_open_restart_warning_outlives_a_reset_counter_and_another_hosts_outage() {
    let mut state = Value::Null;
    for n in 0..3 {
        state = observe(&state, readings(n)).data;
    }
    let mut reset = readings(3);
    reset[1].1.as_mut().unwrap().restarts =
        Some(BTreeMap::from([("user/poller.service".into(), 0)]));
    assert!(!observe(&state, reset).complete);

    // Quiet poller while the builder is silent: not cleared yet, so it is still owed evidence.
    let quiet = |n: u64| {
        let mut rows = readings(n);
        rows[1].1 = Some(counters(1000.0 + 60.0 * n as f64, 100 + 2_400, 60 * n, 6));
        rows
    };
    let mut first = quiet(3);
    first[0].1 = None;
    let first = observe(&state, first);
    assert!(!first.complete);
    let mut second = quiet(4);
    second[1].1.as_mut().unwrap().restarts = None;
    assert!(!observe(&first.data, second).complete);
}
