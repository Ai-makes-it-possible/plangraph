#![cfg(unix)]

#[path = "common/binary.rs"]
mod binary;
mod common;

use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, time::SystemTime};

/// Supply the same probe envelope as a target, independently of the test machine's load.
fn sample(host: &str, age: u64, load: f64, work: Value, build: Value) -> Value {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    json!({
        "probe": {"host_id":host,"ts_ms":now-age*1000,"os":"linux","cpus":8,"load1":load,
            "mem_total_mb":32768,"mem_available_mb":24000,"swap_total_mb":0,"swap_free_mb":0,
            "psi_cpu_avg10":1.0,"psi_mem_avg10":0.0},
        "psi_io_avg10": 2.0, "swap_in_pages_per_s": 0.0, "cpu_limit": 0.85,
        "work":work, "build":build
    })
}

/// One mounted volume observation. Free space is reported on both sides of a virtual disk.
fn volume(path: &str, ssd: bool, guest: u64, backing: Option<u64>) -> Value {
    json!({"path":path,"ssd":ssd,"guest_free":guest<<30,"backing_free":backing.map(|n|n<<30),
        "floor":5_u64<<30})
}

/// The default fixture volume policy chooses the most free eligible space.
fn volumes(rows: Vec<Value>) -> Value {
    json!({"selection":"most-free","volumes":rows})
}

/// A valid registered host with known role memory reserves.
fn registry_host(root: &Path, id: &str, local: bool, worker: bool) -> Value {
    json!({
        "id":id,"aliases":[],"transport":if local {"local"} else {"ssh"},"remote_placement":!local,
        "os":"linux","state_dir":root,
        "caps":{"max_runs":4,"max_writers":2,"max_seats":2,"max_sessions":0,"mem_floor_mb":1024},
        "warmup":{"warmup_s":1,"ramp_mb":if worker {json!({"review":512,"implement":1024})} else {json!({})}},
        "session_mb":512,"roles":if worker {json!(["review","implement"])} else {json!([])}, "repos":{}
    })
}

/// Invoke the production command, with a bounded transport that can only reach scratch replies.
fn place(root: &Path, class: &str, replies: &[(&str, Option<Value>)]) -> Value {
    let mut cmd = Command::new(binary::spawnd());
    let tools = root.join("isolated-tools");
    let config = root.join("config/plangraph");
    fs::create_dir_all(&tools).unwrap();
    fs::create_dir_all(&config).unwrap();
    cmd.env_clear()
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("PATH", &tools);
    let mut hosts = vec![registry_host(root, "fixture-origin", true, false)];
    for (name, reply) in replies {
        hosts.push(registry_host(root, name, false, true));
        if let Some(reply) = reply {
            fs::write(root.join(name), reply.to_string()).unwrap();
        }
    }
    fs::write(
        config.join("hosts.json"),
        json!({
            "version":1,"self":"fixture-origin","hosts":hosts,
        })
        .to_string(),
    )
    .unwrap();
    pg_worker_core::executable_test_support::write_executable(
        tools.join("ssh"),
        r#"#!/bin/sh
for value; do
    case "$value" in fixture-origin|fixture-a|fixture-b|fixture-c|fixture-d) target=$value; break;; esac
done
test -n "$target" || exit 99
test -f "$FIXTURE_REPLIES/$target" || exec /bin/sleep 30
exec /bin/cat "$FIXTURE_REPLIES/$target"
"#,
    );
    let output = cmd
        .args(["place", "--live", "--class", class, "--log"])
        .arg(root.join("decisions.jsonl"))
        .env("FIXTURE_REPLIES", root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let choice: Value = serde_json::from_slice(&output.stdout).unwrap();
    let log = fs::read_to_string(root.join("decisions.jsonl")).unwrap();
    let receipt: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(receipt["decision"], choice);
    choice
}

/// A full backing volume vetoes the exact reservation even with an eligible peer mount.
#[test]
fn target_recheck_requires_headroom_on_the_actual_reserved_mounts() {
    use pg_worker_core::{
        admission::{live, RunClass},
        cargo_build_target::Placement,
        disk_runtime::DiskSpace,
        hosts::HostRegistry,
        work_disks::worktree_root,
        writer_start::Drives,
    };
    let root = common::TempDir::new();
    let registry = HostRegistry::from_json_str(&json!({
        "version":1,"self":"fixture-a","hosts":[registry_host(root.path(), "fixture-a", true, true)],
    }).to_string()).unwrap();
    let work = "/fixture/work";
    let build = "/fixture/build";
    for (work_backing, build_backing, denied) in [
        (4, 30, Some("work")),
        (30, 4, Some("build")),
        (30, 30, None),
    ] {
        let reply = sample(
            "fixture-a",
            0,
            1.0,
            volumes(vec![
                volume(work, false, 70, Some(work_backing)),
                volume("/fixture/other-work", false, 80, None),
            ]),
            volumes(vec![
                volume(build, true, 70, Some(build_backing)),
                volume("/fixture/other-build", true, 80, None),
            ]),
        );
        let drives = Drives {
            work: Some((
                worktree_root(Path::new(work)),
                DiskSpace {
                    free: 70 << 30,
                    total: 100 << 30,
                },
            )),
            build: Some(Placement {
                mount: Some(build.into()),
                ..Placement::default()
            }),
        };
        let (_, choice) = live::choose(&registry, RunClass::Writer, true, |_, _| {
            let reading: live::Sample = serde_json::from_value(reply.clone()).unwrap();
            Ok(reading.for_reservation(&drives, None))
        })
        .unwrap();
        if let Some(role) = denied {
            assert!(choice.host.is_none());
            assert!(choice.refusals[0]
                .reason
                .contains(&format!("no eligible {role} disk")));
            assert!(choice.refusals[0]
                .reason
                .contains("backing_free: Some(4294967296)"));
        } else {
            assert_eq!(choice.host.as_deref(), Some("fixture-a"));
            assert!(
                choice.reason.contains(work) && choice.reason.contains(build),
                "{choice:?}"
            );
            assert!(!choice.reason.contains("other-"), "{choice:?}");
        }
    }
}

/// Get the refusal that the placement receipt records for a candidate.
fn refusal<'a>(choice: &'a Value, host: &str) -> &'a str {
    choice["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["host"] == host)
        .unwrap_or_else(|| panic!("missing refusal for {host}: {choice}"))["reason"]
        .as_str()
        .unwrap()
}

/// A higher-RAM overloaded host cannot win, and eligible stale and silent hosts are explained.
#[test]
fn live_placement_refuses_overload_stale_and_silent_hosts() {
    let root = common::TempDir::new();
    let work = volumes(vec![volume("/fixture/work", false, 30, None)]);
    let row = |host, age, load| sample(host, age, load, work.clone(), Value::Null);
    let mut overloaded = row("fixture-a", 0, 9.0);
    overloaded["probe"]["mem_available_mb"] = json!(28_000);
    let choice = place(
        root.path(),
        "reviewer",
        &[
            ("fixture-a", Some(overloaded)),
            ("fixture-b", Some(row("fixture-b", 0, 1.0))),
            ("fixture-c", Some(row("fixture-c", 300, 1.0))),
            ("fixture-d", None),
        ],
    );
    assert_eq!(choice["host"], "fixture-b", "{choice}");
    assert!(
        refusal(&choice, "fixture-a").contains("load/core"),
        "{choice}"
    );
    assert!(refusal(&choice, "fixture-c").contains("old"), "{choice}");
    assert!(
        refusal(&choice, "fixture-d").contains("timed out"),
        "{choice}"
    );
    let inputs = choice["inputs"]["fixture-a"].as_str().unwrap();
    assert!(
        inputs.contains("psi_io_avg10=2") && inputs.contains("psi_cpu_avg10=1"),
        "{inputs}"
    );
}

/// A later work volume changes the winner only if both sides of its virtual disk have room.
#[test]
fn live_placement_ranks_all_work_volumes_using_guest_backing_minimum() {
    for (backing, winner) in [(4, "fixture-b"), (60, "fixture-a")] {
        let root = common::TempDir::new();
        let a = volumes(vec![
            volume("/fixture/full", false, 0, None),
            volume("/fixture/virtual", false, 70, Some(backing)),
        ]);
        let b = volumes(vec![volume("/fixture/work", false, 30, None)]);
        let choice = place(
            root.path(),
            "reviewer",
            &[
                (
                    "fixture-a",
                    Some(sample("fixture-a", 0, 1.0, a, Value::Null)),
                ),
                (
                    "fixture-b",
                    Some(sample("fixture-b", 0, 1.0, b, Value::Null)),
                ),
            ],
        );
        assert_eq!(choice["host"], winner, "{choice}");
        if backing < 5 {
            assert!(
                refusal(&choice, "fixture-a").contains("backing"),
                "{choice}"
            );
        } else {
            assert!(choice["observations"]["fixture-a"]
                .as_str()
                .unwrap()
                .contains("/fixture/virtual"));
        }
    }
}

/// Hard drives can hold work, while build seats need independent SSD headroom.
#[test]
fn live_placement_uses_distinct_work_and_build_roles() {
    let root = common::TempDir::new();
    let work = volumes(vec![volume("/fixture/work", false, 90, None)]);
    let build = |free| {
        volumes(vec![
            volume("/fixture/hdd", false, 200, None),
            volume("/fixture/ssd", true, free, None),
        ])
    };
    let mut a = sample("fixture-a", 0, 1.0, work.clone(), build(2));
    a["probe"]["mem_available_mb"] = json!(28_000);
    let b = sample("fixture-b", 0, 1.0, work, build(30));
    let replies = [("fixture-a", Some(a)), ("fixture-b", Some(b))];
    let review = place(root.path(), "reviewer", &replies);
    assert_eq!(review["host"], "fixture-a", "{review}");
    let build = place(root.path(), "reviewer_build", &replies);
    assert_eq!(build["host"], "fixture-b", "{build}");
    assert!(
        refusal(&build, "fixture-a").contains("build disk"),
        "{build}"
    );
    let observed = build["observations"]["fixture-b"].as_str().unwrap();
    assert!(
        observed.contains("/fixture/work") && observed.contains("/fixture/ssd"),
        "{observed}"
    );
}
