#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;

use pg_worker_core::worker_host::{Phase, Store};
use serde_json::{json, Value};
use std::{
    fs,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn the_first_miss_emits_one_alert_and_recovery_keeps_the_affected_runs() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let config = root.join("plangraph");
    let state = root.join("state");
    let bin = root.join("bin");
    let row = state.join("runs/run-example");
    for dir in [&config, &row, &bin] {
        fs::create_dir_all(dir).unwrap();
    }
    let host = |id: &str, transport: &str| {
        json!({
            "id":id,"aliases":[],"transport":transport,"os":"linux",
            "state_dir":state,"session_mb":1,"roles":["implement"],
            "caps":{"max_runs":2,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},
            "repos":{}
        })
    };
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"observer","hosts":[host("observer","local"),host("worker","ssh")]}).to_string(),
    )
    .unwrap();
    fs::write(
        row.join("record.json"),
        r#"{"run_id":"run-example","host":"worker","status":"running"}"#,
    )
    .unwrap();
    for program in ["ssh", "tailscale"] {
        let file = bin.join(program);
        pg_worker_core::executable_test_support::write_private_executable(
            &file,
            format!("#!/bin/sh\nprintf '%s\n' {program} >> \"$FIXTURE_ROOT/probe-log\"\nif [ ! -f \"$FIXTURE_ROOT/reachable\" ]; then exit 255; fi\n"),
        );
    }
    let tick = || {
        let result = Command::new(binary::spawnd())
            .arg("worker-liveness")
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("XDG_CONFIG_HOME", root)
            .env("FIXTURE_ROOT", root)
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    };
    let store = Store::new(&state, "worker").unwrap();
    let events = || {
        fs::read_dir(state.join("watchdog/outbox"))
            .into_iter()
            .flatten()
            .map(|entry| -> Value {
                serde_json::from_slice(&fs::read(entry.unwrap().path()).unwrap()).unwrap()
            })
            .collect::<Vec<_>>()
    };
    tick();
    assert_eq!(store.phase().unwrap(), Phase::Unreachable);
    assert_eq!(events().len(), 1);
    assert_eq!(events()[0]["rule"], "worker-host-unreachable");
    assert_eq!(events()[0]["host"], "worker");
    tick();
    assert_eq!(store.phase().unwrap(), Phase::Unreachable);
    tick();
    assert_eq!(events().len(), 1);
    assert_eq!(events()[0]["unknown_run_ids"], json!(["run-example"]));

    fs::remove_file(row.join("record.json")).unwrap();
    fs::write(root.join("reachable"), "").unwrap();
    tick();
    assert_eq!(store.phase().unwrap(), Phase::Ready);
    let emitted = events();
    assert_eq!(emitted.len(), 2);
    let clear = emitted
        .iter()
        .find(|event| event["rule"] == "worker-host-recovered")
        .unwrap();
    assert_eq!(clear["unknown_run_ids"], json!(["run-example"]));
    let calls = fs::read_to_string(root.join("probe-log")).unwrap();
    assert_eq!(calls.lines().filter(|line| *line == "ssh").count(), 6);
    assert_eq!(calls.lines().filter(|line| *line == "tailscale").count(), 4);
}

#[test]
fn delivery_continues_past_failed_events_and_quarantines_permanent_refusals() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let config = root.join("plangraph");
    let state = root.join("state");
    let outbox = state.join("watchdog/outbox");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&outbox).unwrap();
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"observer","hosts":[{
            "id":"observer","aliases":[],"transport":"local","os":"linux",
            "state_dir":state,"session_mb":1,"roles":[],
            "caps":{"max_runs":1,"max_writers":0,"max_seats":0,"max_sessions":0,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"repos":{}
        }]})
        .to_string(),
    )
    .unwrap();
    let names = ["retry", "refused", "success"].map(|name| {
        format!(
            "{:020}-worker-host-{name}.json",
            match name {
                "retry" => 1,
                "refused" => 2,
                _ => 3,
            }
        )
    });
    for name in &names {
        fs::write(outbox.join(name), "{}").unwrap();
    }
    let bridge = root.join("plangraph-bridge");
    fs::create_dir(&bridge).unwrap();
    let executable = bridge.join("plangraph");
    pg_worker_core::executable_test_support::write_private_executable(
        &executable,
        "#!/bin/sh\ncase \"$2\" in\n*-retry.json) exit 1;;\n*-refused.json) exit 3;;\nesac\n",
    );
    let result = Command::new(binary::spawnd())
        .args(["worker-liveness", "--deliver"])
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .env("XDG_CONFIG_HOME", root)
        .env("PATH", &bridge)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(outbox.join(&names[0]).exists());
    assert!(state.join("watchdog/rejected").join(&names[1]).exists());
    assert!(!outbox.join(&names[1]).exists());
    assert!(!outbox.join(&names[2]).exists());
}

#[test]
fn spawnd_ready_alerts_on_missing_daemon() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let config = root.join("plangraph");
    let state = root.join("state");
    let bin = root.join("bin");
    for dir in [&config, &state, &bin] {
        fs::create_dir_all(dir).unwrap();
    }
    let host = |id: &str, transport: &str| {
        json!({
            "id":id,"aliases":[],"transport":transport,"os":"linux",
            "state_dir":state,"session_mb":1,"roles":["implement"],
            "caps":{"max_runs":2,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},
            "repos":{}
        })
    };
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"observer","hosts":[host("observer","local"),host("worker","ssh")]}).to_string(),
    )
    .unwrap();
    // The host answers SSH; `daemon` holds what its `ready` call does.
    pg_worker_core::executable_test_support::write_private_executable(
        bin.join("ssh"),
        "#!/bin/sh\ncase \"$*\" in *'pg-spawnd ready'*) . \"$FIXTURE_ROOT/daemon\";; esac\n",
    );
    pg_worker_core::executable_test_support::write_private_executable(
        bin.join("tailscale"),
        "#!/bin/sh\nexit 0\n",
    );
    let tick = |daemon: &str| {
        fs::write(root.join("daemon"), daemon).unwrap();
        let mut child = Command::new(binary::spawnd())
            .arg("worker-liveness")
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("XDG_CONFIG_HOME", root)
            .env("FIXTURE_ROOT", root)
            .env("PATH", &bin)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!("the tick ran past its deadline");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "{status}");
        let mut events: Vec<Value> = fs::read_dir(state.join("watchdog/outbox"))
            .into_iter()
            .flatten()
            .map(|entry| serde_json::from_slice(&fs::read(entry.unwrap().path()).unwrap()).unwrap())
            .collect();
        events.sort_by_key(|event| event["sequence"].as_u64());
        events
    };
    let ready = r#"echo '{"status":"ready","checks":{}}'"#;
    let absent = r#"echo '{"status":"absent","checks":{}}'; exit 2"#;
    let stale = r#"echo '{"status":"unready","checks":{"binary":"stale"}}'; exit 1"#;
    let silent = "exit 0";
    assert!(tick(ready).is_empty());
    assert!(tick(silent).is_empty());
    assert!(tick("exit 255").is_empty());
    assert!(tick("echo 'connection lost'; exit 1").is_empty());
    let events = tick(absent);
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["rule"], "worker-host-daemon-unavailable");
    assert_eq!(events[0]["host"], "worker");
    assert_eq!(events[0]["recipient"], "routing");
    assert_eq!(tick(silent).len(), 1, "no receipt clears nothing");
    assert_eq!(tick(absent).len(), 1, "one alert per state");
    let events = tick(stale);
    assert_eq!(events[1]["rule"], "worker-host-daemon-stale");
    assert_eq!(events[1]["down_since"], events[0]["down_since"]);
    let events = tick(ready);
    assert_eq!(events[2]["rule"], "worker-host-daemon-recovered");
    // A readiness call that never returns is cut off and reads as no answer.
    assert_eq!(tick("exec /usr/bin/sleep 60").len(), 3);
    assert_eq!(
        Store::new(&state, "worker").unwrap().phase().unwrap(),
        Phase::Ready,
        "the daemon's state leaves placement alone"
    );
}
