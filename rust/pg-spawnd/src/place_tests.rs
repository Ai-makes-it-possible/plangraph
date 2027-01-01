use super::observe;
use chrono::DateTime;
use pg_worker_core::{hosts::HostRegistry, run::record_io::atomic_write_private};
use serde_json::{json, Value};
use std::fs;

/// Native dispatch journals the same sweep as eligible and expired within a single second.
#[test]
fn native_dispatch_logs_subsecond_readiness_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let registry = HostRegistry::from_json_str(
        &json!({
            "version": 1, "self": "fixture", "hosts": [{
                "id": "fixture", "aliases": [], "os": "linux", "transport": "local",
                "roles": ["implement"], "state_dir": state, "env": {}, "repos": {},
                "caps": {"max_runs": 4, "max_writers": 4, "max_seats": 0,
                         "max_sessions": 1, "mem_floor_mb": 1024},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1
            }]
        })
        .to_string(),
    )
    .unwrap();
    let shadow = state.join("placement-shadow");
    let request = json!({
        "now": 1599, "class": "writer", "demand": {"mem_mb": 4096, "cores": 1.0},
        "hosts": [{
            "host": "fixture", "ts": 1599, "reachable": true, "placement_open": true,
            "running_writers": 0, "mem_floor_mb": 1024,
            "mem_total_mb": 32000, "mem_available_mb": 16000, "cpus": 8, "load1": 0.5,
            "swap_in_pages_per_s": 0.0, "psi_mem_avg10": 0.1, "work_free_bytes": 300_u64 << 30,
            "capabilities": {
                "checked_at": 1000, "checked_at_subsec_nanos": 250_000_000,
                "sandbox_ok": true, "tools_ok": true, "tokens_ok": true,
                "trust_ok": true, "keeper_ok": true, "run_root_ok": true
            }
        }]
    });
    atomic_write_private(
        &shadow.join("implement.json"),
        &serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();

    for nanos in [249_999_999, 250_000_001] {
        let instant = DateTime::from_timestamp(1600, nanos).unwrap();
        observe(state, "implement", || Ok(registry.clone()), || instant).unwrap();
    }

    let log = fs::read_to_string(shadow.join("decisions.jsonl")).unwrap();
    let rows: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 2, "{log}");
    for row in &rows {
        assert_eq!(row["now"], 1600);
        assert_eq!(row["class"], "writer");
    }
    let fresh = &rows[0]["decision"];
    assert_eq!(fresh["host"], "fixture", "{fresh}");
    assert_eq!(fresh["ranking"], json!(["fixture"]));
    assert_eq!(fresh["refusals"], json!([]));
    let expired = &rows[1]["decision"];
    assert_eq!(expired["host"], Value::Null, "{expired}");
    assert_eq!(expired["ranking"], json!([]));
    assert_eq!(
        expired["refusals"],
        json!([{"host":"fixture","reason":"unknown: readiness 601 s old"}])
    );
}
