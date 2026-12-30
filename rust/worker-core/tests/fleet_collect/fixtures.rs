use pg_worker_core::{fleet_collect::Observation, host_probe::HostProbe};

/// Configure an isolated real receiver and its timer's compatibility snapshot.
#[cfg(target_os = "linux")]
pub(super) fn setup_peer_receiver(
    home: &std::path::Path,
    receiver: &serde_json::Value,
) -> std::path::PathBuf {
    use serde_json::json;
    use std::fs;
    let config = home.join("peer/.config/plangraph");
    let snapshot = home.join("peer-state/fleet/local.json");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
    let inventory = home.join("peer-inventory");
    let run = inventory.join("runs/run-fixture");
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-fixture","host":"heather","role":"implement","status":"running"
        })
        .to_string(),
    )
    .unwrap();
    let mut receiver = receiver.clone();
    receiver["env"] = json!({"PLANGRAPH_SPAWN_STATE":inventory});
    fs::write(
        config.join("hosts.json"),
        json!({
            "version": 1, "self": "heather", "hosts": [receiver],
        })
        .to_string(),
    )
    .unwrap();
    snapshot
}

/// Assert the chosen transport and exercise the current receiver or the old command contract.
#[cfg(target_os = "linux")]
pub(super) fn fake_peer_ssh(bin: &std::path::Path) {
    pg_worker_core::executable_test_support::write_executable(
        bin.join("ssh"),
        r#"#!/bin/sh
case "$6" in
    heather)
        case "$FIXTURE_TRANSPORT" in
            wsl)
                [ "$#" = 13 ] || exit 9
                [ "$7 $8 $9 ${10} ${11} ${12}" = "wsl.exe --distribution Fixture --exec sh -c" ] || exit 9
                case "${13}" in
                    \"*\") request=${13#\"}; request=${request%\"} ;;
                    *) exit 9 ;;
                esac
                ;;
            posix) [ "$#" = 7 ] || exit 9; request=$7 ;;
            *) exit 9 ;;
        esac
        case "$request" in
            'exec /usr/bin/timeout --signal=KILL 4s cat -- ~/.local/state/plangraph/host-ready/heather.json')
                exec /bin/cat "$HOME/keeper.json" ;;
            'exec /usr/bin/timeout --signal=KILL 4s ~/.local/bin/pg-fleet-series observe heather')
                case "$FIXTURE_GENERATION" in
                    legacy) printf '%s\n' 'pg-fleet-series: usage: pg-fleet-series sample' >&2; exit 1 ;;
                    current) exec /usr/bin/env -i HOME="$HOME/peer" "$FIXTURE_RECEIVER" observe heather ;;
                    *) exit 9 ;;
                esac
                ;;
            "exec /usr/bin/timeout --signal=KILL 4s cat -- '$HOME/peer-state/fleet/local.json'")
                [ "$FIXTURE_GENERATION" = legacy ] || exit 9
                exec /bin/cat "$HOME/peer-state/fleet/local.json" ;;
            *) exit 9 ;;
        esac
        ;;
    juniper) exec /bin/sleep 30 ;;
    *) exit 9 ;;
esac
"#,
    );
}

/// Publish at the readiness boundary and after a peer advances the round past it.
#[test]
fn publisher_rechecks_readiness_after_peer_reads() {
    use super::{admission, fleet_collect, writer_host, HostRegistry, Readiness};
    use serde_json::json;
    use std::{
        io,
        sync::{
            atomic::{AtomicU64, Ordering},
            mpsc, Mutex,
        },
        time::Duration,
    };

    let state = tempfile::tempdir().unwrap();
    let host = |id, transport| writer_host(state.path(), id, transport);
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"fern","hosts":[host("fern","local"),host("heather","ssh")]})
            .to_string(),
    )
    .unwrap();
    let checked_at = 401;
    let sampled_at = 1000;
    let disk_free = 125_u64 << 30;
    let work_free = 200_u64 << 30;
    let cargo_free = 190_u64 << 30;
    for (finished_at, refusal) in [(1001, None), (1002, Some("unknown: readiness 601 s old"))] {
        let clock = AtomicU64::new(sampled_at);
        let (verified, pending) = mpsc::channel();
        let pending = Mutex::new(pending);
        fleet_collect::publish(
            state.path(),
            &registry,
            || clock.load(Ordering::Relaxed),
            |host| {
                if host.id == "heather" {
                    pending
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                    clock.store(finished_at, Ordering::Relaxed);
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "fixture peer timed out",
                    ));
                }
                let mut snapshot = serde_json::to_value(observed(&host.id, sampled_at)).unwrap();
                snapshot["state_disk_free_bytes"] = json!(disk_free);
                Ok(serde_json::from_value::<fleet_collect::Snapshot>(snapshot).unwrap())
            },
            |_| {
                admission::host_ready_age(clock.load(Ordering::Relaxed), checked_at)?;
                let ready = Readiness {
                    capabilities: serde_json::from_value(json!({"checked_at":checked_at})).unwrap(),
                    work_free_bytes: Some(work_free),
                    cargo_free_bytes: Some(cargo_free),
                };
                verified.send(()).unwrap();
                Ok(ready)
            },
        )
        .unwrap();
        let path = state.path().join("placement-shadow/implement.json");
        let request: admission::Request =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(request.now, finished_at);
        let local = &request.hosts[0];
        assert_eq!(local.ts, sampled_at);
        assert_eq!(local.load1, Some(2.0));
        assert_eq!(local.mem_available_mb, Some(16000));
        assert_eq!(local.observation_error, None);
        assert_eq!(local.readiness_refusal.as_deref(), refusal);
        assert_eq!(
            local.state_disk_free_bytes,
            refusal.is_none().then_some(disk_free)
        );
        assert_eq!(
            local.work_free_bytes,
            refusal.is_none().then_some(work_free)
        );
        assert_eq!(
            local.cargo_free_bytes,
            refusal.is_none().then_some(cargo_free)
        );
        let peer = &request.hosts[1];
        assert!(!peer.reachable);
        assert_eq!(
            peer.observation_error.as_deref(),
            Some("fixture peer timed out")
        );
    }
}

/// A probe reply with the previous real counter observation already projected.
pub(super) fn observed(host: &str, at: u64) -> Observation {
    Observation {
        probe: HostProbe {
            host_id: host.into(),
            os: "linux".into(),
            mem_total_mb: 32000,
            mem_available_mb: 16000,
            swap_total_mb: 4000,
            swap_free_mb: 3000,
            cpus: 8,
            load1: Some(2.0),
            load5: Some(3.0),
            load15: None,
            psi_mem_avg10: Some(0.2),
            psi_cpu_avg10: Some(0.4),
            swap_in_pages: Some(100),
            ts_ms: at * 1000,
        },
        swap_in_pages_per_s: Some(0.5),
        disk_pct: Some(30.0),
        runs: 1,
        ready: 1,
        running_writers: Some(1),
        writer_inventory_error: None,
        sessions: ["example-session".to_owned()].into(),
        oom_kill: Some(2),
        top_rss: vec![],
    }
}

/// Check the live local disk and the two distinct failures in the published request.
#[cfg(target_os = "linux")]
pub(super) fn assert_disk_observations(
    state: &std::path::Path,
    request: &serde_json::Value,
    local: &Observation,
) {
    let local_snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state.join("fleet/local.json")).unwrap()).unwrap();
    let local_disk = &request["hosts"][0]["state_disk_free_bytes"];
    assert!(
        local_disk.as_u64().is_some_and(|bytes| bytes > 0),
        "{request}"
    );
    assert_eq!(*local_disk, local_snapshot["state_disk_free_bytes"]);
    let measured = pg_worker_core::disk_runtime::disk_space(&state.join("fleet")).unwrap();
    let published_free = local_disk.as_u64().unwrap();
    // Filesystem capacity is stable while other processes may change its free space.
    assert!(published_free <= measured.total, "{measured:?}");
    let expected_pct = 100.0 * (measured.total - published_free) as f64 / measured.total as f64;
    let history = pg_worker_core::fleet_series::read(&state.join("fleet/fern.ndjson")).unwrap();
    assert!((local.disk_pct.unwrap() - expected_pct).abs() < 1e-9);
    assert!((history[0].disk_pct.unwrap() - expected_pct).abs() < 1e-9);
    assert_eq!(
        request["hosts"][0]["mem_available_mb"],
        local.probe.mem_available_mb
    );
    assert_eq!(
        request["hosts"][0]["load1"],
        serde_json::json!(local.probe.load1)
    );
    let refused = &request["hosts"][1];
    assert_eq!(refused["cargo_free_bytes"], serde_json::Value::Null);
    assert_eq!(refused["state_disk_free_bytes"], serde_json::Value::Null);
    assert_eq!(
        refused["readiness_refusal"],
        "local: host-ready identity mismatch; controller: failed readiness: disk.mount: floor; doctor: failed"
    );
    assert!(refused["observation_error"].is_null());
    assert_eq!(
        request["hosts"][2]["observation_error"],
        "command timed out"
    );
}

/// Differentiate a syntax failure from a shape failure without including fixture values.
#[cfg(target_os = "linux")]
pub(super) fn assert_peer_diagnostics(
    path: &std::path::Path,
    legacy: &serde_json::Value,
    read_peer: impl Fn() -> serde_json::Value,
) {
    let check = |payload: &str, expected: &str| {
        std::fs::write(path, payload).unwrap();
        let row = read_peer();
        let reason = row["observation_error"].as_str().unwrap();
        assert!(reason.starts_with(expected), "{reason}");
        assert!(!reason.contains("fixture payload"), "{reason}");
        assert_eq!(row["reachable"], false, "{row}");
    };
    check(
        "{\n  \"probe\": }",
        "invalid peer snapshot JSON at line 2, column ",
    );
    let mut bad_probe = legacy.clone();
    bad_probe["probe"]["mem_total_mb"] = serde_json::json!("fixture payload");
    let bad_probe = serde_json::to_string_pretty(&bad_probe).unwrap();
    let line = bad_probe
        .lines()
        .position(|line| line.contains("mem_total_mb"))
        .unwrap()
        + 1;
    check(
        &bad_probe,
        &format!("invalid peer snapshot schema in observation at line {line}, column "),
    );
    let mut bad_disk = legacy.clone();
    bad_disk["state_disk_free_bytes"] = serde_json::json!("fixture payload");
    check(
        &bad_disk.to_string(),
        "invalid peer snapshot schema at state_disk_free_bytes",
    );
    let out_of_range = bad_disk.to_string().replace("\"fixture payload\"", "1e400");
    check(
        &out_of_range,
        "invalid peer snapshot schema at state_disk_free_bytes",
    );
    let mut missing_probe = legacy.clone();
    missing_probe.as_object_mut().unwrap().remove("probe");
    check(
        &missing_probe.to_string(),
        "invalid peer snapshot schema in observation at line 1, column ",
    );
    check("[]", "invalid peer snapshot schema at root");
}
