use serde_json::{json, Value};

#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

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
fn a_private_repository_keeps_its_local_admission_queue() {
    let mut request = json!({"compare_local":true,"public":false});
    let may_queue = |request| placement_request("--overflow-queue", request);
    assert_eq!(may_queue(request.clone()), true);
    request["public"] = json!(true);
    assert_eq!(may_queue(request.clone()), false);
    request["retry_native_disk"] = json!(true);
    assert_eq!(may_queue(request.clone()), true);
    request["sandbox_blocked"] = json!(true);
    assert_eq!(may_queue(request), false);
}

#[test]
fn native_placement_refuses_an_invalid_request() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["place", "--overflow-json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"invalid json")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("invalid overflow placement request"),
        "{output:?}"
    );
}

#[cfg(unix)]
#[test]
fn legacy_overflow_dispatches_an_admitted_local_fallback() {
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path();
    let lookup = home.join("bin");
    let config = home.join("config/plangraph");
    let repo = home.join("repo");
    let mount = home.join("build-mount");
    std::fs::create_dir(&lookup).unwrap();
    std::fs::create_dir(&repo).unwrap();
    std::fs::create_dir(&mount).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let card = home.join("card.json");
    let prompt = home.join("prompt");
    std::fs::write(&card, r#"{"host":"requested-worker"}"#).unwrap();
    std::fs::write(&prompt, "fixture prompt").unwrap();
    for (public, floor) in [(false, 0_u64), (true, 0), (true, 1_000_000_000)] {
        std::fs::write(
            config.join("hosts.json"),
            json!({
                "self":"fixture",
                "public_repos":if public { vec!["plangraph"] } else { vec![] },
                "hosts":[{
                    "id":"fixture", "os":"linux", "transport":"local",
                    "roles":["implement"], "caps":{"mem_floor_mb":floor},
                    "warmup":{"ramp_mb":{"implement":1}},
                    "repos":{"plangraph":{"root":repo}}
                }]
            })
            .to_string(),
        )
        .unwrap();
        let output = pg_worker_core::host_command::capture(
            placement_python(home, &lookup)
                .env("PLANGRAPH_DISK_FLOOR_GB", "0")
                .env("PLANGRAPH_BUILD_MOUNTS", &mount)
                .env("PG_TEST_BUILD_MOUNT", &mount)
                .args(["-m", "plangraph.spawner.overflow", "spawn", "--repo"])
                .arg(&repo)
                .arg("--card")
                .arg(&card)
                .arg("--prompt")
                .arg(&prompt)
                .arg("--state")
                .arg(home.join("runs"))
                // Only the local spawn parser consumes this flag, before starting a run.
                .args(["--wait", "fixture-local-dispatch"]),
            std::time::Duration::from_secs(15),
        )
        .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert_eq!(
            stderr.contains("invalid float value: 'fixture-local-dispatch'"),
            floor == 0,
            "public={public} floor={floor}: {stderr}"
        );
        if floor != 0 {
            let record: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(record["status"], "refused");
        }
    }
}

/// Run the real Python entry point with a fixture transport isolated from live configuration.
#[cfg(unix)]
fn placement_python(home: &std::path::Path, lookup: &std::path::Path) -> std::process::Command {
    let spawnd = std::path::Path::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    let mut python = test_python::command();
    python
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env(
            "PATH",
            std::env::join_paths([
                lookup,
                spawnd.parent().unwrap(),
                std::path::Path::new("/usr/bin"),
                std::path::Path::new("/bin"),
            ])
            .unwrap(),
        )
        .env("FIXTURE_SPAWND", spawnd)
        .env_remove("PG_JAIL_BIN")
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove("PLANGRAPH_WORKTREE_MOUNTS")
        .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
        .env("PLANGRAPH_CARGO_TARGET_DIR", home.join("cargo"));
    python
}

#[test]
fn native_comparison_preserves_the_native_and_review_diff_policy() {
    for (role, native, review_diff, explicit_host, expected) in [
        ("review", false, false, false, false),
        ("review", false, true, false, true),
        ("implement", true, false, false, true),
        ("implement", false, false, true, true),
    ] {
        let request = json!({
            "role": role, "native": native, "review_diff": review_diff,
            "explicit_host": explicit_host, "explicit_cwd": true
        });
        assert_eq!(
            placement_request("--overflow-compare", request.clone()),
            expected,
            "{request}"
        );
    }
}

/// Older readiness without a usable core count remains eligible on memory.
#[test]
fn native_placement_uses_cpu_only_with_a_positive_core_count() {
    for (cores, load, measured) in [
        (json!(0), json!(2.5), false),
        (Value::Null, json!(2.5), false),
        (json!(10), Value::Null, false),
        (json!(10), json!(2.5), true),
    ] {
        let decision = select_overflow(json!({
            "local_mem_mb": 0, "role_mb": 1024, "floor_mb": 2048, "public": true,
            "ready_records":{"worker":{
                "ssh": true, "ok": true, "fresh": true, "live_runs": 0,
                "mem_available_mb": 8000, "role_mb": 1024, "floor_mb": 2048,
                "disk_free_gb": 30, "writer_cores": cores, "load1": load, "psi_cpu_avg10": 1.5
            }}
        }));
        assert_eq!(decision["host"], "worker", "{decision}");
        let reason = decision["reason"].as_str().unwrap();
        assert_eq!(
            reason.contains("load_per_core=0.25"),
            measured,
            "{decision}"
        );
        assert_eq!(reason.contains("psi_avg10=1.50"), measured, "{decision}");
    }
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
    assert_eq!(select_overflow(request.clone())["host"], "first");

    request["explicit_host"] = Value::Null;
    request["ready_records"]["first"]["placement_fallback"] = json!(true);
    request["ready_records"]["second"]["load1"] = Value::Null;
    assert_eq!(select_overflow(request.clone())["host"], "second");

    request["leg"] = json!("review-leg");
    request["ready_records"]["second"]["served_legs_checked_at"] =
        json!(pg_worker_core::run::finalize::now() - 1.0);
    request["ready_records"]["second"]["served_legs"] =
        json!({"review-leg":{"served":false,"reason":"fixture unavailable"}});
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
fn local_admission_keeps_a_stable_reason_with_an_explicit_host() {
    let mut request = json!({
        "local_mem_mb": 32_000, "role_mb": 1024, "floor_mb": 2048,
        "public": true, "explicit_host": "requested",
        "ready_records": {
            "requested": {"refusal": "fixture unavailable"},
            "other": {
                "ssh": "fixture", "ok": true, "fresh": true, "live_runs": 0,
                "mem_available_mb": 6000, "role_mb": 1024, "floor_mb": 2048
            }
        }
    });
    let decision = select_overflow(request.clone());
    assert!(decision["host"].is_null(), "{decision}");
    assert!(decision["reason"]
        .as_str()
        .unwrap()
        .starts_with("local room;"));
    request["ready_records"]["requested"] = request["ready_records"]["other"].clone();
    assert_eq!(select_overflow(request.clone())["host"], "requested");
    request["remote_required"] = json!(true);
    request["ready_records"]["requested"] = json!({"refusal": "fixture unavailable"});
    assert_eq!(select_overflow(request)["host"], "other");

    let local = select_overflow(json!({
        "local_mem_mb": 32_000, "role_mb": 1024, "floor_mb": 2048,
        "public": true, "local_host": "fixture", "explicit_host": "fixture"
    }));
    assert!(local["host"].is_null(), "{local}");
    let reason = local["reason"].as_str().unwrap();
    assert_eq!(reason.split(';').next(), Some("local room"));
    assert!(reason.contains("; explicit host"), "{local}");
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
