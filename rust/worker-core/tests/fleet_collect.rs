use pg_worker_core::{
    admission::{self, RunClass},
    fleet_collect::{self, Observation},
    fleet_series::{self, Sample, HISTORY_SAMPLES},
    host_probe::HostProbe,
    hosts::HostRegistry,
};
use serde_json::json;

/// A probe reply with the previous real counter observation already projected.
fn observed(host: &str, at: u64) -> Observation {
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
        sessions: ["example-session".to_owned()].into(),
        oom_kill: Some(2),
        top_rss: vec![],
    }
}

/// One collector pass publishes both projections from one reading and uses the history bound.
#[test]
fn publishes_one_observation_to_bounded_private_history_and_shadow() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().join("fleet");
    std::fs::create_dir(&dir).unwrap();
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"fern","hosts":[{
            "id":"fern","aliases":[],"os":"linux","transport":"local","roles":["implement"],
            "state_dir":state.path(),"warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "session_mb":4096,"repos":{}
        }]}).to_string(),
    ).unwrap();
    let path = dir.join("fern.ndjson");
    let history = (1..=HISTORY_SAMPLES)
        .map(|minute| {
            serde_json::to_string(&Sample {
                host: "fern".into(),
                ts: minute as u64 * 60,
                reachable: true,
                ..Sample::default()
            })
            .unwrap()
                + "\n"
        })
        .collect::<String>();
    std::fs::write(&path, history).unwrap();
    let now = (HISTORY_SAMPLES as u64 + 1) * 60;
    let calls = std::sync::atomic::AtomicUsize::new(0);
    fleet_collect::publish(
        state.path(),
        &registry,
        || now,
        |host| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(observed(&host.id, now))
        },
        |_| None,
    )
    .unwrap();
    assert_eq!(calls.into_inner(), 1);
    let rows = fleet_series::read(&path).unwrap();
    assert_eq!(rows.len(), HISTORY_SAMPLES);
    assert_eq!(rows[0].ts, 120);
    let row = rows.last().unwrap();
    let request = admission::shadow::read(state.path(), "implement", now, || Ok(registry))
        .unwrap()
        .unwrap();
    assert_eq!(request.class, RunClass::Writer);
    let reading = &request.hosts[0];
    assert_eq!(row.ts, reading.ts);
    assert_eq!(row.cpu_load, reading.load1);
    assert_eq!(row.cores, reading.cpus.unwrap());
    assert_eq!(row.mem_avail_mb, reading.mem_available_mb);
    assert_eq!(row.psi_mem_avg10, reading.psi_mem_avg10);
    assert_eq!(row.swap_used_mb, reading.swap_used_mb);
    assert_eq!(row.sessions, ["example-session".to_owned()].into());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in [path, state.path().join("placement-shadow/implement.json")] {
            assert_eq!(
                std::fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}

/// Run the installed entry point with one WSL peer reply and one blocked SSH read.
#[cfg(target_os = "linux")]
#[test]
fn sample_command_uses_registry_wsl_hop_and_bounds_a_slow_read() {
    use std::{fs, process::Command};
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    let bin = home.path().join("bin");
    let state = home.path().join("state");
    let at = fleet_collect::now();
    for dir in [&config, &bin, &state] {
        fs::create_dir_all(dir).unwrap();
    }
    let host = |id, transport| {
        json!({
            "id":id,"aliases":[],"os":"linux","transport":transport,"roles":["implement"],
            "state_dir":state,"warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "session_mb":4096,"repos":{}
        })
    };
    let mut wsl = host("heather", "ssh");
    wsl["wsl_distro"] = json!("Fixture");
    wsl["ssh_target"] = json!("heather");
    wsl["warmup"]["ramp_mb"]["implement"] = json!(8192);
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"fern",
        "hosts":[host("fern","local"),wsl,host("juniper","ssh")]})
        .to_string(),
    )
    .unwrap();
    fs::write(
        home.path().join("peer.json"),
        serde_json::to_vec(&observed("heather", at)).unwrap(),
    )
    .unwrap();
    pg_worker_core::executable_test_support::write_executable(
        bin.join("ssh"),
        r#"#!/bin/sh
case "$6" in
    heather)
        [ "$7 $8 $9 ${10} ${11} ${12}" = "wsl.exe --distribution Fixture --exec cat --" ] || exit 9
        [ "${13}" = "$HOME/state/fleet/local.json" ] || exit 9
        exec /bin/cat "$HOME/peer.json"
        ;;
    juniper) exec /bin/sleep 30 ;;
    *) exit 9 ;;
esac
"#,
    );
    let reply = Command::new(env!("CARGO_BIN_EXE_pg-fleet-series"))
        .env_clear()
        .env("HOME", home.path())
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .env("PATH", bin)
        .arg("sample")
        .output()
        .unwrap();
    assert!(reply.status.success(), "{reply:?}");
    let output = String::from_utf8(reply.stdout).unwrap();
    let lines: Vec<serde_json::Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{output}");
    assert_eq!(lines[1]["host"], "heather");
    assert_eq!(lines[1]["collected"], true);
    assert_eq!(lines[2]["host"], "juniper");
    assert_eq!(lines[2]["reason"], "command timed out");
    let request: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("placement-shadow/implement.json")).unwrap())
            .unwrap();
    assert_eq!(request["demand"]["mem_mb"], 8192);
    let row = fleet_series::read(&state.join("fleet/heather.ndjson"))
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(row.ts, at);
    assert_eq!(row.cpu_load, Some(2.0));
    let down = fleet_series::read(&state.join("fleet/juniper.ndjson"))
        .unwrap()
        .pop()
        .unwrap();
    assert!(!down.reachable);
}
