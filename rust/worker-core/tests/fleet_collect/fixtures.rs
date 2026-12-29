use pg_worker_core::{fleet_collect::Observation, host_probe::HostProbe};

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
        "local: host-ready identity mismatch; keeper: failed readiness: disk.mount: floor; doctor: failed"
    );
    assert!(refused["observation_error"].is_null());
    assert_eq!(
        request["hosts"][2]["observation_error"],
        "command timed out"
    );
}
