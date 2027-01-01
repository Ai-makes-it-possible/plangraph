use pg_worker_core::{fleet_collect::Observation, host_probe::HostProbe};

/// Require the selected transport and run the controller's actual shell command in a fixture home.
#[cfg(target_os = "linux")]
pub(super) fn fake_fleet_ssh(bin: &std::path::Path) {
    pg_worker_core::executable_test_support::write_executable(
        bin.join("ssh"),
        r#"#!/bin/sh
run_posix() {
    /usr/bin/env -i HOME="$HOME/guest" PATH=/usr/bin:/bin /bin/sh -c "$1"
    status=$?
    # OpenSSH reports a signal from an exec'd remote timeout as 255.
    case "$1:$status" in "exec "*:137) exit 255 ;; esac
    exit "$status"
}
case "$6" in
    heather)
        bound='/usr/bin/timeout --signal=KILL 4s cat --'
        report="$bound ~/.local/state/plangraph/host-ready/heather.json"
        posix_exit='; exit $?'
        snapshot="$HOME/peer-state/fleet/local.json"
        case "$FIXTURE_TRANSPORT" in
            wsl)
                [ "$#" = 13 ] || [ "$#" = 16 ] || exit 9
                [ "$7 $8 $9 ${10}" = "wsl.exe --distribution Fixture --exec" ] || exit 9
                if [ "$#" = 16 ] && [ "${11} ${12} ${13} ${14} ${15}" = '/usr/bin/timeout --signal=KILL 4s cat --' ] && [ "${16}" = "$snapshot" ]; then
                    /usr/bin/timeout --signal=KILL 4s /bin/cat -- "$snapshot"
                    exit "$?"
                fi
                [ "${11} ${12}" = 'sh -c' ] && [ "${13}" = "\"exec $report\"" ] || exit 9
                request=${13#\"}; request=${request%\"}
                /usr/bin/env -i HOME="$HOME/guest" PATH=/usr/bin:/bin /bin/sh -c "$request"
                exit "$?"
                ;;
            posix)
                [ "$#" = 7 ] || exit 9
                case "$7" in
                    "$bound '$snapshot'$posix_exit"|"$report$posix_exit"|"exec $bound '$snapshot'"|"exec $report")
                        run_posix "$7" ;;
                    *) exit 9 ;;
                esac
                ;;
            *) exit 9 ;;
        esac
        ;;
    juniper) exec /bin/sleep 30 ;;
    *) exit 9 ;;
esac
"#,
    );
}

/// Block a real controller cat and distinguish its destination timeout from the SSH caller deadline.
#[cfg(target_os = "linux")]
pub(super) fn assert_controller_destination_timeout(
    report: &std::path::Path,
    sample: &impl Fn(&str) -> std::process::Output,
    transport: &str,
) {
    use std::{ffi::CString, fs, os::unix::ffi::OsStrExt};
    fs::remove_file(report).unwrap();
    let path = CString::new(report.as_os_str().as_bytes()).unwrap();
    // SAFETY: the C string lives through mkfifo and names a disposable fixture path.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let start = std::time::Instant::now();
    let reply = sample(transport);
    assert!(
        start.elapsed() >= std::time::Duration::from_secs(4),
        "{reply:?}"
    );
    assert!(reply.status.success(), "{reply:?}");
    let output = String::from_utf8(reply.stdout).unwrap();
    let peer: serde_json::Value = serde_json::from_str(output.lines().nth(1).unwrap()).unwrap();
    assert_eq!(peer["collected"], true, "{peer}");
    assert_eq!(
        peer["readiness_refusal"],
        "local: host-ready identity mismatch; controller: command timed out"
    );
    fs::remove_file(report).unwrap();
}

/// Block a real peer snapshot read: it ends at the destination timeout with a timeout reason.
#[cfg(target_os = "linux")]
pub(super) fn assert_blocked_peer_snapshot(
    snapshot: &std::path::Path,
    sample: &impl Fn(&str) -> std::process::Output,
) {
    use std::{ffi::CString, fs, os::unix::ffi::OsStrExt};
    fs::remove_file(snapshot).unwrap();
    let path = CString::new(snapshot.as_os_str().as_bytes()).unwrap();
    // SAFETY: the C string lives through mkfifo and names a disposable fixture path.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let start = std::time::Instant::now();
    let reply = sample("posix");
    let took = start.elapsed();
    assert!(
        took >= std::time::Duration::from_secs(4),
        "{took:?} {reply:?}"
    );
    let output = String::from_utf8(reply.stdout).unwrap();
    let peer: serde_json::Value = serde_json::from_str(output.lines().nth(1).unwrap()).unwrap();
    assert_eq!(peer["collected"], false, "{peer}");
    assert_eq!(peer["reason"], "command timed out", "{peer}");
    fs::remove_file(snapshot).unwrap();
}

/// The healthy controller report carries every capability the chooser requires: it picks the peer.
#[cfg(target_os = "linux")]
pub(super) fn assert_chooser_selects_peer(state: &std::path::Path) {
    let request: serde_json::Value = serde_json::from_slice(
        &std::fs::read(state.join("placement-shadow/implement.json")).unwrap(),
    )
    .unwrap();
    let choice =
        pg_worker_core::admission::decide(&serde_json::from_value(request).unwrap()).unwrap();
    assert_eq!(choice.host.as_deref(), Some("heather"), "{choice:?}");
}

/// Keep the original sweep time and the timer's physical readings in placement evidence.
#[cfg(target_os = "linux")]
pub(super) fn assert_controller_projection(
    healthy: &serde_json::Value,
    checked_at: chrono::DateTime<chrono::Utc>,
) {
    assert_eq!(healthy["host"], "heather");
    assert_eq!(
        healthy["capabilities"]["checked_at"],
        checked_at.timestamp()
    );
    assert_eq!(
        healthy["capabilities"]["checked_at_subsec_nanos"],
        123_000_000
    );
    assert_eq!(healthy["state_disk_free_bytes"], 125_u64 << 30);
    assert_eq!(healthy["work_free_bytes"], 300_u64 << 30);
    assert_eq!(healthy["cargo_free_bytes"], 200_u64 << 30);
    assert_eq!(healthy["mem_available_mb"], 16000);
    assert_eq!(healthy["load1"], 2.0);
    assert_eq!(healthy["running_writers"], 1);
}

/// A fresh controller report cannot qualify a stale timer snapshot or renew its timestamp.
#[cfg(target_os = "linux")]
pub(super) fn assert_stale_snapshot(
    path: &std::path::Path,
    at: u64,
    read_peer: &impl Fn() -> serde_json::Value,
) {
    let snapshot = serde_json::to_string(&observed("heather", at - 121)).unwrap();
    std::fs::write(path, snapshot).unwrap();
    let row = read_peer();
    assert_eq!(row["ts"], at - 121);
    let reason = row["observation_error"].as_str().unwrap();
    assert!(
        reason.starts_with("unknown: reading ") && reason.ends_with(" s old"),
        "{row}"
    );
    for field in [
        "running_writers",
        "mem_available_mb",
        "capabilities",
        "work_free_bytes",
    ] {
        assert!(row[field].is_null(), "{field}: {row}");
    }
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
