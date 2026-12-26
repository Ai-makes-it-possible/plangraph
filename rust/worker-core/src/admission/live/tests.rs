use super::*;
use crate::admission::{decide, release, tests::reading};
use serde_json::json;

/// Each live resource gate uses its own measurement and requires an installed attestation.
#[test]
fn live_writer_gates_load_and_release_without_counting_places() {
    let mut host = reading("fixture", 32, 24, 8, 6.0);
    host["live"] = json!(true);
    host["max_load_per_core"] = json!(0.75);
    host["writers_running"] = json!(2);
    host["writer_places"] = json!(2);
    let mut request: Request = serde_json::from_value(json!({
        "now":1000, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[host]
    }))
    .unwrap();
    assert!(decide(&request).unwrap().refusals[0]
        .reason
        .contains("release"));
    request.hosts[0].release = Some(release::ReleaseEvidence {
        contract: release::ReleaseContract::default(),
        activation: release::Activation::Active,
        installed_at: Some(900),
        behind_main: Some(0),
    });
    assert!(decide(&request).unwrap().refusals[0]
        .reason
        .contains("load/core"));
    request.hosts[0].load1 = Some(1.0);
    assert_eq!(decide(&request).unwrap().ranking, ["fixture"]);
}

/// An old installation needs its own evidence that it is still current.
#[test]
fn old_installed_release_uses_only_its_own_lag_for_admission() {
    let mut host: HostReading = serde_json::from_value(reading("fixture", 32, 24, 8, 0.0)).unwrap();
    host.live = true;
    host.capabilities.as_mut().unwrap().checkout_behind_main = Some(0);
    host.release = Some(release::ReleaseEvidence {
        contract: release::ReleaseContract::default(),
        activation: release::Activation::Active,
        installed_at: Some(1),
        behind_main: None,
    });
    assert!(host
        .require_release(release::ReleaseContract::default(), 100_000)
        .is_err());
    host.release.as_mut().unwrap().behind_main = Some(0);
    host.capabilities.as_mut().unwrap().checkout_behind_main = Some(4);
    assert_eq!(
        host.require_release(release::ReleaseContract::default(), 100_000),
        Ok(0)
    );
}

/// A fresh failure has no borrowed reading, and reply identity and time are checked.
#[test]
fn probes_refuse_wrong_identity_skew_and_unreachable() {
    let probe: HostProbe = serde_json::from_value(serde_json::json!({
        "host_id":"target","ts_ms":100_000,"os":"fixture","mem_total_mb":8000,
        "mem_available_mb":6000,"swap_total_mb":0,"swap_free_mb":0,"cpus":6
    }))
    .unwrap();
    let matching = Sample::received("target", Some(probe.clone()), Some(130_000));
    assert_eq!(matching.received_at_ms, Some(130_000));
    assert!(matching.error.is_none());
    assert_eq!(matching.probe.unwrap().work_free_bytes, None);
    let skew = Sample::received("target", Some(probe.clone()), Some(131_000));
    assert_eq!(skew.error.as_deref(), Some("unknown: clock skew 31000 ms"));
    let wrong = Sample::received("wrong", Some(probe), Some(100_000));
    assert_eq!(wrong.error.as_deref(), Some("unknown: probe host mismatch"));
    let fresh_failure = Sample::received("target", None, Some(130_001));
    assert_eq!(
        fresh_failure.error.as_deref(),
        Some("unknown: host unreachable")
    );
    assert!(fresh_failure.probe.is_none());
    assert!(fresh_failure.received_at_ms.is_none());
}

/// A failed checkout comparison and an unreadable neighbor leave compatible live work usable.
#[test]
fn compatible_lag_survives_the_readiness_sweep_and_bad_peer() {
    let state = tempfile::tempdir().unwrap();
    let ready = state.path().join("host-ready");
    std::fs::create_dir(&ready).unwrap();
    let entry = |id: &str, transport: &str| {
        serde_json::json!({
            "id":id,"aliases":[],"os":"linux","transport":transport,"roles":["implement"],
            "state_dir":state.path(),"repos":{},"session_mb":1024,"remote_placement":true,
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1024}},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024}
        })
    };
    let registry = HostRegistry::from_json_str(
        &serde_json::json!({
            "version":1,"self":"worker","hosts":[entry("worker","local"), entry("broken","ssh")]
        })
        .to_string(),
    )
    .unwrap();
    let candidates: Vec<_> = registry
        .hosts
        .iter()
        .map(|host| Candidate {
            host,
            last_resort: false,
            memory_floor_mb: None,
            require_windows_memory: false,
        })
        .collect();
    let now = 100_000;
    let samples = candidates
        .iter()
        .map(|candidate| {
            let id = candidate.host.id.as_str();
            let probe = serde_json::from_value(serde_json::json!({
                "host_id":id,"ts_ms":now*1000,"os":"fixture","mem_total_mb":32000,
                "mem_available_mb":25000,"swap_total_mb":0,"swap_free_mb":0,"cpus":8,
                "load1":0.0,"load5":0.0,"swap_in_pages_per_s":0.0,"psi_mem_avg10":0.0,
                "work_free_bytes":200_u64<<30,"cargo_free_bytes":190_u64<<30,
                "writer_places":4,"writers_running":0,"cargo_tools_ok":true,
                "release":{"launch_protocol":1,"run_record_schema":1,"placement_record_schema":1,
                    "activation":"active","installed_at":now-100,"behind_main":16}
            }))
            .unwrap();
            Sample::received(id, Some(probe), Some(now * 1000))
        })
        .collect();
    let fleet = Fleet::new(state.path(), &registry, &candidates);
    let readings = Readings {
        fleet: &fleet,
        samples,
        now,
        readiness_time: chrono::DateTime::from_timestamp(now as i64, 100_000_000).unwrap(),
    };
    let mut row = serde_json::json!({
        "host":"worker","ok":false,"checked_at":"1970-01-02T03:46:40.010Z", "behind_main":16,
        "checkout_sha":"checkout", "main_sha":"main",
        "failures":["behind_main: 16 behind","checkout: behind","memory: below_floor",
                    "disk: disk_low: free 2 GB","build-target: disk_low: free 3 GB"],
        "sandbox_ok":true,"tools_ok":true,"tokens_ok":true,"trust_ok":true,
        "keeper_ok":true,"run_root_ok":true,"target_dir_ok":true
    });
    let report = ready.join("worker.json");
    std::fs::write(&report, row.to_string()).unwrap();
    std::fs::write(ready.join("broken.json"), "{").unwrap();
    let choice = decide(&readings.request(RunClass::Writer)).unwrap();
    assert_eq!(choice.host.as_deref(), Some("worker"));
    assert_eq!(
        choice.refusals[0].reason,
        "unknown: unreadable host-ready report"
    );
    let sweep = readings.sweep(None);
    assert_eq!(sweep.hosts["broken"].unknown_sweeps, 1);
    assert_eq!(sweep.hosts["worker"].unknown_sweeps, 0);

    row["failures"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("tools: failed"));
    std::fs::write(report, row.to_string()).unwrap();
    let choice = decide(&readings.request(RunClass::Writer)).unwrap();
    assert!(choice.host.is_none());
    assert!(choice
        .refusals
        .iter()
        .any(|refusal| refusal.reason.contains("tools: failed")));
}
