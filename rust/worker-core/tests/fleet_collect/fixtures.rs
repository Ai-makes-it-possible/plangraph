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
    fs::create_dir_all(home.join("peer-state")).unwrap();
    for generation in ["peer", "legacy", "slow"] {
        fs::create_dir_all(home.join(generation).join(".local/bin")).unwrap();
    }
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_pg-fleet-series"),
        home.join("peer/.local/bin/pg-fleet-series"),
    )
    .unwrap();
    pg_worker_core::executable_test_support::write_executable(
        home.join("legacy/.local/bin/pg-fleet-series"),
        "#!/bin/sh\nprintf '%s\\n' 'pg-fleet-series: usage: pg-fleet-series sample' >&2\nexit 1\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        home.join("slow/.local/bin/pg-fleet-series"),
        "#!/bin/sh\nexec /bin/sleep 30\n",
    );
    let ready = home.join("peer/.local/state/plangraph/host-ready");
    fs::create_dir_all(&ready).unwrap();
    std::os::unix::fs::symlink(home.join("keeper.json"), ready.join("heather.json")).unwrap();
    let state_home = home.join("peer-inventory");
    let inventory = state_home.join("plangraph");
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
    fs::write(
        config.join("plangraph.env"),
        format!("XDG_STATE_HOME=\"{}\"\n", state_home.display()),
    )
    .unwrap();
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

/// Refuse an SSH-only spawn root that would hide the occupied inventory in the shared XDG root.
#[cfg(target_os = "linux")]
#[test]
fn observer_refuses_a_process_spawn_override_of_the_shared_xdg_root() {
    let home = tempfile::tempdir().unwrap();
    let receiver = super::writer_host(&home.path().join("peer-state"), "heather", "local");
    setup_peer_receiver(home.path(), &receiver);
    let idle = home.path().join("idle");
    std::fs::create_dir_all(idle.join("runs")).unwrap();
    let reply = std::process::Command::new(env!("CARGO_BIN_EXE_pg-fleet-series"))
        .env_clear()
        .env("HOME", home.path().join("peer"))
        .env("PLANGRAPH_SPAWN_STATE", idle)
        .args(["observe", "heather"])
        .output()
        .unwrap();
    assert_eq!(reply.status.code(), Some(1), "{reply:?}");
    assert_eq!(
        reply.stderr,
        b"pg-fleet-series: ambiguous plangraph.env inventory\n"
    );
    assert!(reply.stdout.is_empty(), "{reply:?}");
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
            *host-ready/heather.json*) guest=peer ;;
            *)
                printf '%s\n' connect >> "$HOME/peer-reads"
                case "$FIXTURE_GENERATION" in
                    current) guest=peer ;;
                    legacy|slow) guest=$FIXTURE_GENERATION ;;
                    *) exit 9 ;;
                esac
                ;;
        esac
        exec /usr/bin/env -i HOME="$HOME/$guest" PATH=/usr/bin:/bin /bin/sh -c "$request"
        ;;
    juniper) exec /bin/sleep 30 ;;
    *) exit 9 ;;
esac
"#,
    );
}

/// Exercise one-connection WSL fallback and the far-side timeout, independently of SSH expiry.
#[cfg(target_os = "linux")]
pub(super) fn assert_wsl_rollout(
    home: &std::path::Path,
    snapshot: &std::path::Path,
    row: &serde_json::Value,
    sample: impl Fn(&str, &str) -> std::process::Output,
) {
    use std::fs;
    fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
    fs::write(snapshot, row.to_string()).unwrap();
    let reads = || {
        fs::read_to_string(home.join("peer-reads"))
            .unwrap()
            .lines()
            .count()
    };
    let before = reads();
    let peer_summary = |generation| {
        let result = sample("wsl", generation);
        assert!(result.status.success(), "{result:?}");
        let output = String::from_utf8(result.stdout).unwrap();
        serde_json::from_str::<serde_json::Value>(output.lines().nth(1).unwrap()).unwrap()
    };
    let legacy = peer_summary("legacy");
    assert_eq!(legacy["collected"], true, "{legacy}");
    assert_eq!(
        legacy["reading_at"],
        row["probe"]["ts_ms"].as_u64().unwrap() / 1000
    );
    assert_eq!(reads(), before + 1);

    // A caller-side cutoff has the distinct reason "command timed out".
    let slow = peer_summary("slow");
    assert_eq!(slow["reason"], "command failed", "{slow}");
    assert_eq!(reads(), before + 2);
    fs::remove_file(snapshot).unwrap();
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
