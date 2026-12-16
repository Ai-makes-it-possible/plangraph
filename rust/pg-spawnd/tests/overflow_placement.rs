use serde_json::{json, Value};

/// Exercise the same stdin protocol used by the launch adapter.
fn select_overflow(request: Value) -> Value {
    placement_request("--overflow-json", request)
}

/// Invoke the placement boundary with the same input and output as the launch adapter.
fn placement_request(mode: &str, request: Value) -> Value {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["place", mode])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "placement command refused input");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn registered_checkout_compares_unnamed_builds_and_requested_hosts() {
    let compare = |role, explicit_cwd, explicit_host| {
        placement_request(
            "--overflow-compare",
            json!({
                "role": role, "explicit_cwd": explicit_cwd, "explicit_host": explicit_host
            }),
        )
    };
    assert_eq!(compare("implement", false, false), true);
    assert_eq!(compare("check", false, false), true);
    assert_eq!(compare("implement", true, false), false);
    assert_eq!(compare("implement", true, true), true);
    assert_eq!(compare("research", false, false), false);
}

#[test]
fn overflow_ranks_eligible_hosts_by_cpu_and_honors_an_admitted_card_host() {
    let host = |free, load, pressure| {
        json!({
            "ssh": true, "ok": true, "fresh": true, "live_runs": 0,
            "mem_available_mb": free, "role_mb": 1024, "floor_mb": 2048,
            "disk_free_gb": 30, "writer_cores": 10, "load1": load, "psi_cpu_avg10": pressure
        })
    };
    let mut request = json!({
        "local_mem_mb": 0, "role_mb": 1024, "floor_mb": 2048,
        "public": true, "remote_first": true,
        "host_order": ["first", "second", "light", "busy", "no_disk"],
        "ready_records": {
            "first": host(4000, 3, 2), "second": host(50000, 3, 2),
            "light": host(8000, 3, 1), "busy": host(90000, 8, 0),
            "no_disk": host(8000, 1, 0)
        }
    });
    request["ready_records"]["no_disk"]["disk_free_gb"] = json!(1);
    let decision = select_overflow(request.clone());
    assert_eq!(decision["host"], "light");
    let reason = decision["reason"].as_str().unwrap();
    for detail in [
        "cpu_headroom",
        "load_per_core=0.30",
        "psi_avg10=1.00",
        "free_mb=8000",
    ] {
        assert!(reason.contains(detail), "{reason}");
    }
    request["ready_records"]["light"]["ok"] = json!(false);
    assert_eq!(select_overflow(request.clone())["host"], "first");
    request["explicit_host"] = json!("second");
    let decision = select_overflow(request.clone());
    assert_eq!(decision["host"], "second");
    assert!(decision["reason"]
        .as_str()
        .unwrap()
        .contains("explicit host"));
    request["ready_records"]["second"]["cpu_load_threshold"] = json!(0.3);
    assert_eq!(select_overflow(request)["host"], "first");
}

#[test]
fn a_public_checkout_overflows_when_local_memory_is_below_its_floor() {
    let request = json!({
        "local_mem_mb": 4000, "role_mb": 2048, "floor_mb": 3000,
        "public": true, "compare_local": null,
        "ready_records": {"worker": {
            "ssh": "fixture", "ok": true, "fresh": true, "live_runs": 0,
            "mem_available_mb": 6000, "role_mb": 2048, "floor_mb": 3000
        }}
    });
    assert_eq!(select_overflow(request)["host"], "worker");
}

#[test]
fn example_profile_inherits_the_configured_cpu_threshold() {
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut request = json!({
        "local_mem_mb": 0, "role_mb": 1024, "floor_mb": 2048,
        "public": true, "explicit_host": "example-host", "profile_checkout": checkout,
        "ready_records": {
            "example-host": {
                "ssh": true, "ok": true, "fresh": true, "live_runs": 0,
                "mem_available_mb": 8000, "role_mb": 1024, "floor_mb": 2048,
                "disk_free_gb": 30, "writer_cores": 10, "load1": 7.0
            }
        }
    });
    request["ready_records"]["other"] = request["ready_records"]["example-host"].clone();
    request["ready_records"]["other"]["load1"] = json!(2.0);
    assert_eq!(select_overflow(request.clone())["host"], "example-host");

    request["ready_records"]["example-host"]["cpu_load_threshold"] = json!(0.65);
    let decision = select_overflow(request);
    assert_eq!(decision["host"], "other");
    assert!(decision["reason"]
        .as_str()
        .unwrap()
        .contains("cpu_busy threshold=0.65"));
}

#[test]
fn placement_reads_cpu_from_the_admitted_readiness_snapshot() {
    let readiness = tempfile::tempdir().unwrap();
    let projection = |memory| {
        json!({
            "ssh": "fixture", "ok": true, "fresh": true, "live_runs": 0,
            "mem_available_mb": memory, "role_mb": 1024, "floor_mb": 2048,
            "disk_free_gb": 30, "writer_cores": 10
        })
    };
    let a = projection(20_000);
    let b = projection(8_000);
    let now = std::time::SystemTime::now();
    let checked = chrono::DateTime::<chrono::Utc>::from(now).to_rfc3339();
    let write = |name: &str, mut row: Value, load: f64| {
        row["host"] = json!(name);
        row["checked_at"] = json!(checked);
        row["load1"] = json!(load);
        row["psi_cpu_avg10"] = json!(2.0);
        std::fs::write(
            readiness.path().join(format!("{name}.json")),
            row.to_string(),
        )
        .unwrap();
    };
    write("a", a.clone(), 8.0);
    write("b", b.clone(), 1.0);
    let request = json!({
        "local_mem_mb": 0, "role_mb": 1024, "floor_mb": 2048,
        "public": true, "remote_first": true,
        "readiness_dir": readiness.path(), "ready_records": {"a": a, "b": b}
    });
    let decision = select_overflow(request.clone());
    assert_eq!(decision["host"], "b");
    assert!(decision["reason"]
        .as_str()
        .unwrap()
        .contains("load_per_core=0.10"));

    write("b", projection(7_000), 4.0);
    let decision = select_overflow(request);
    assert_eq!(decision["host"], "b");
    assert!(!decision["reason"]
        .as_str()
        .unwrap()
        .contains("load_per_core=0.40"));
}
