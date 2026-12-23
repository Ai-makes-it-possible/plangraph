use pg_worker_core::worker_host::{Observation, Phase, Readiness, Store};
use std::fs;
use tempfile::tempdir;

#[test]
fn long_outage_recovers_without_an_onboarding_command() {
    let state = tempdir().unwrap();
    let store = Store::new(state.path(), "worker-a").unwrap();
    let tick = |now, ssh| {
        store
            .observe_liveness(Observation {
                now,
                ssh,
                tailscale: Some(ssh),
                remote_runs: None,
                placed_runs: Default::default(),
            })
            .unwrap()
    };
    assert_eq!(tick(60, false), Phase::Unreachable);
    assert_eq!(tick(120, false), Phase::Unreachable);
    assert_eq!(tick(720, false), Phase::Unreachable);
    assert_eq!(tick(780, true), Phase::Ready);
}

#[test]
fn maintenance_suppresses_paging_until_expiry() {
    use serde_json::Value;
    use std::collections::BTreeSet;

    let state = tempdir().unwrap();
    let store = Store::new(state.path(), "worker-a").unwrap();
    store.set_maintenance(10, 150).unwrap();
    assert_eq!(store.phase().unwrap(), Phase::Rejoining);
    let tick = |now, ssh| {
        store.observe_liveness(Observation {
            now,
            ssh,
            tailscale: Some(ssh),
            remote_runs: None,
            placed_runs: BTreeSet::from(["run-example".into()]),
        })
    };
    assert_eq!(tick(20, false).unwrap(), Phase::Rejoining);
    assert_eq!(tick(80, false).unwrap(), Phase::Rejoining);
    let dir = state.path().join("watchdog/outbox");
    let read = || -> Vec<Value> {
        let mut paths = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        paths.sort();
        paths
            .iter()
            .map(|path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
            .collect()
    };
    assert_eq!(read()[0]["recipient"], "host-health");
    assert_eq!(read()[0]["maintenance_until"], 150);
    assert_eq!(tick(150, false).unwrap(), Phase::Unreachable);
    assert_eq!(read()[1]["rule"], "worker-host-unreachable");
    assert_eq!(read()[1]["recipient"], "routing");
    assert_eq!(read()[1]["maintenance_until"], 150);
    assert_eq!(tick(210, true).unwrap(), Phase::Ready);
    assert_eq!(read()[2]["rule"], "worker-host-recovered");
    assert_eq!(
        read()[2]["unknown_run_ids"],
        serde_json::json!(["run-example"])
    );
}

#[test]
fn an_outbox_failure_leaves_placement_blocked_and_retries_the_alert() {
    use std::collections::BTreeSet;

    let state = tempdir().unwrap();
    let store = Store::new(state.path(), "worker-a").unwrap();
    let dir = state.path().join("watchdog/outbox");
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    fs::write(&dir, "blocked").unwrap();
    let tick = |now| {
        store.observe_liveness(Observation {
            now,
            ssh: false,
            tailscale: Some(false),
            remote_runs: None,
            placed_runs: BTreeSet::new(),
        })
    };
    assert!(tick(10).is_err());
    assert_eq!(store.phase().unwrap(), Phase::Unreachable);
    fs::remove_file(&dir).unwrap();
    tick(130).unwrap();
    tick(190).unwrap();
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

/// One probe of a reachable worker that started at `now`.
fn probe(store: &Store, now: u64, daemon: Option<Readiness>) -> std::io::Result<()> {
    let observed = Observation {
        now,
        ssh: true,
        tailscale: Some(true),
        remote_runs: None,
        placed_runs: Default::default(),
    };
    store
        .observe_host(observed, now * 1_000_000_000, daemon)
        .map(drop)
}

fn daemon_events(state: &std::path::Path) -> Vec<serde_json::Value> {
    let mut events: Vec<serde_json::Value> = fs::read_dir(state.join("watchdog/outbox"))
        .into_iter()
        .flatten()
        .map(|entry| serde_json::from_slice(&fs::read(entry.unwrap().path()).unwrap()).unwrap())
        .collect();
    events.sort_by_key(|event| event["sequence"].as_u64());
    events
}

fn unavailable() -> Readiness {
    Readiness::Unavailable(vec!["codex".into()])
}

#[test]
fn spawnd_ready_outbox_deduplicates_and_recovers() {
    let state = tempdir().unwrap();
    let store = Store::new(state.path(), "worker-a").unwrap();
    probe(&store, 5, None).unwrap();
    let phase = store.phase().unwrap();
    for (now, readiness) in [
        (10, Some(Readiness::Ready)),
        (20, Some(unavailable())),
        (30, Some(unavailable())),
        (35, None),
        (40, Some(Readiness::Ready)),
        (50, Some(Readiness::Ready)),
    ] {
        probe(&store, now, readiness).unwrap();
    }
    let events = daemon_events(state.path());
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0]["rule"], "worker-host-daemon-unavailable");
    assert_eq!(events[0]["failed_checks"], serde_json::json!(["codex"]));
    assert_eq!(events[1]["rule"], "worker-host-daemon-recovered");
    assert_eq!(events[1]["down_since"], 20);
    assert_eq!(store.phase().unwrap(), phase, "SSH placement state");
    // A probe that started earlier and ends later changes nothing.
    assert!(probe(&store, 45, Some(unavailable())).is_err());
    assert_eq!(daemon_events(state.path()).len(), 2);
}

#[test]
fn spawnd_ready_changes_survive_an_unwritable_outbox() {
    let state = tempdir().unwrap();
    let store = Store::new(state.path(), "worker-a").unwrap();
    let outbox = state.path().join("watchdog/outbox");
    fs::create_dir_all(outbox.parent().unwrap()).unwrap();
    fs::write(&outbox, "not a directory").unwrap();
    for (now, readiness) in [
        (10, unavailable()),
        (20, Readiness::Ready),
        (30, unavailable()),
    ] {
        assert!(probe(&store, now, Some(readiness)).is_err());
    }
    fs::remove_file(&outbox).unwrap();
    probe(&store, 40, None).unwrap();
    let rules: Vec<_> = daemon_events(state.path())
        .iter()
        .map(|event| event["rule"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        rules,
        [
            "worker-host-daemon-unavailable",
            "worker-host-daemon-recovered",
            "worker-host-daemon-unavailable"
        ]
    );
}

#[test]
fn spawnd_ready_orders_probes_started_within_one_second() {
    let state = tempdir().unwrap();
    let store = Store::new(state.path(), "worker-a").unwrap();
    let observed = |ssh| Observation {
        now: 10,
        ssh,
        tailscale: Some(ssh),
        remote_runs: None,
        placed_runs: Default::default(),
    };
    // The probe that started later ends first.
    store
        .observe_host(observed(true), 10_000_000_002, Some(Readiness::Ready))
        .unwrap();
    assert!(store
        .observe_host(observed(false), 10_000_000_001, Some(unavailable()))
        .is_err());
    assert_eq!(store.phase().unwrap(), Phase::Ready);
    assert!(daemon_events(state.path()).is_empty());
}
