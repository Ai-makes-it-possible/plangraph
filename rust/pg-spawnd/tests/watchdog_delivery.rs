//! Exercise the watchdog and remote notification entry points with isolated state.
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::host_command::capture_with_environment_until;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    path::Path,
    process::{Command, Output},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Run the actual Python caller with the checkout's Rust reconciliation helper.
fn watchdog_command(state: &Path) -> Command {
    let mut command = test_python::command();
    let path = command
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
        .unwrap();
    let spawnd = test_python::cargo_binary("pg-spawnd").unwrap();
    let path = env::join_paths(
        [state.join("bin"), spawnd.parent().unwrap().to_path_buf()]
            .into_iter()
            .chain(env::split_paths(path)),
    )
    .unwrap();
    command
        .current_dir(state)
        .env("PATH", path)
        .env("HOME", state)
        .env("USERPROFILE", state)
        .env("XDG_CONFIG_HOME", state.join("config"))
        .env("XDG_STATE_HOME", state.join("state"))
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env("PLANGRAPH_HOST", "fixture")
        .env("PLANGRAPH_LIFECYCLE_PUBLISHER", spawnd)
        .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
        .env_remove("PLANGRAPH_SETTINGS")
        .env_remove("PLANGRAPH_ENV_FILE")
        .env_remove("PLANGRAPH_ATTEMPT_COVERAGE")
        .env_remove("PLANGRAPH_REVIEW_ACCEPTANCE")
        .env_remove("PLANGRAPH_WATCHDOG_DELIVERY")
        .env_remove("PLANGRAPH_SPAWN_NOTIFY_CMD")
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE");
    command
}

/// Complete one watchdog tick and retain its output for failure diagnostics.
fn tick(state: &Path) {
    assert_success(
        capture_with_environment_until(
            watchdog_command(state)
                .args(["-m", "plangraph.spawner.stall_watchdog", "tick"])
                .env("PLANGRAPH_PROBE_MAX_PER_TICK", "bad"),
            Instant::now() + Duration::from_secs(30),
        )
        .unwrap(),
    );
}

/// Write a run record that a real tick can discover on disk.
fn write_run(state: &Path, id: &str, record: &str) -> std::path::PathBuf {
    let directory = state.join("runs").join(id);
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("record.json");
    fs::write(&path, record).unwrap();
    path
}

/// Read the persisted outbox by event ID so replays can compare exact payloads.
fn outbox(state: &Path) -> BTreeMap<String, Value> {
    fs::read_dir(state.join("watchdog/outbox"))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let path = entry.path();
            let event = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            (
                path.file_stem().unwrap().to_str().unwrap().to_owned(),
                event,
            )
        })
        .collect()
}

/// Show the real subprocess diagnostics if any fixture command fails.
fn assert_success(output: Output) {
    assert!(output.status.success(), "{output:?}");
}

/// Two separate ticks retain the original findings and spend the default cap once.
#[test]
fn invalid_cap_keeps_findings_and_resumes_after_restart() {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path();
    for number in 0..30 {
        let id = format!("run-{number}");
        let record = json!({"status":"running", "started":0, "pid":null, "run_id":id});
        write_run(state, &id, &record.to_string());
    }
    tick(state);
    let saved = outbox(state);
    assert_eq!(
        saved
            .values()
            .filter(|event| event["rule"] == "unknown")
            .count(),
        25
    );
    assert_eq!(
        saved
            .values()
            .filter(|event| event["rule"] == "findings-capped")
            .count(),
        1
    );
    tick(state);
    let resumed = outbox(state);
    assert_eq!(
        resumed
            .values()
            .filter(|event| event["rule"] == "unknown")
            .count(),
        30
    );
    assert_eq!(
        resumed
            .values()
            .filter(|event| event["rule"] == "findings-capped")
            .count(),
        1
    );
    for (id, event) in saved {
        assert_eq!(resumed.get(&id), Some(&event));
    }
}

/// The first tick spends one delivery batch on the newest run even with an older backlog.
#[test]
fn first_tick_delivers_fresh_attempt_during_historical_backlog() {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let old_ended = now - 7 * 86_400;
    let fresh_id = "run-fresh";
    for (id, ended) in (0..26)
        .map(|number| (format!("run-{number}"), old_ended))
        .chain([(fresh_id.to_owned(), now - 60)])
    {
        let record = json!({
            "run_id": id, "started": ended - 60, "ended": ended,
            "status": "completed", "role": "implement", "exit_code": 0
        });
        write_run(state, &id, &record.to_string());
    }

    let spawnd = test_python::cargo_binary("pg-spawnd").unwrap();
    let output = capture_with_environment_until(
        watchdog_command(state)
            .env("PATH", spawnd.parent().unwrap())
            .env("PG_URL", "fixture")
            .env("PG_TOKEN_FILE", state.join("unused-token"))
            .args([
                "-c",
                r#"
import json, sys
from contextlib import redirect_stdout
from unittest.mock import patch
from plangraph.spawner import stall_watchdog

with (patch('plangraph.spawner.runner.spawn_service'),
      patch.object(stall_watchdog, 'read_claims', return_value=[]),
      patch('plangraph.spawner.notify.KeeperSink.spawn_attempt') as delivered,
      redirect_stdout(sys.stderr)):
    status = stall_watchdog.main(['tick'])
print(json.dumps([call.args[0]['attempt_id'] for call in delivered.call_args_list]))
raise SystemExit(status)
"#,
            ]),
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    let delivered: Vec<String> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(delivered.len(), 25, "{output:?}");
    assert_eq!(delivered.first().map(String::as_str), Some(fresh_id));
    assert_eq!(
        fs::read_to_string(state.join("runs").join(fresh_id).join("attempt.delivered")).unwrap(),
        "delivered\n"
    );
}

/// A corrupt record produces one durable, retryable notification across reconciliation.
#[cfg(unix)]
#[test]
fn corrupt_record_notification_retries_with_the_same_event() {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path();
    let record = write_run(state, "run-bad", "{");
    tick(state);
    assert_eq!(fs::read_to_string(&record).unwrap(), "{");
    let diagnostics = fs::read_to_string(state.join("watchdog/bad-records.json")).unwrap();
    assert!(diagnostics.contains("run-bad"));
    let saved = outbox(state);
    assert_eq!(saved.len(), 1, "{saved:?}");
    let (id, event) = saved.iter().next().unwrap();
    assert_eq!(event["rule"], "unknown");
    assert_eq!(event["run_id"], "run-bad");
    assert!(event.get("cancelled").is_none());

    let bin = state.join("bin");
    fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink(test_python::command().get_program(), bin.join("python3")).unwrap();
    pg_worker_core::executable_test_support::write_private_executable(
        bin.join("ssh"),
        "#!/bin/sh\nfor command in \"$@\"; do :; done\nexec /bin/sh -c \"$command\"\n",
    );
    pg_worker_core::executable_test_support::write_private_executable(
        bin.join("notify"),
        "#!/bin/sh\nset -eu\nif [ ! -e sent ]; then /bin/cat >sent; exit 1; fi\n/bin/cat >>sent\n",
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let poll = || {
        assert_success(
            capture_with_environment_until(
                watchdog_command(state)
                    .args([
                        "-m",
                        "plangraph.spawner.remote_probe",
                        "--host",
                        "fixture",
                        "--notify-cmd",
                        "notify",
                    ])
                    .env("PLANGRAPH_PROBE_ROOT", &root),
                Instant::now() + Duration::from_secs(30),
            )
            .unwrap(),
        )
    };
    poll();
    tick(state);
    assert_eq!(outbox(state), saved);
    poll();
    let sent = fs::read_to_string(state.join("sent")).unwrap();
    let events: Vec<Value> = sent
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events, [event.clone(), event.clone()]);
    let poll_state: Value =
        serde_json::from_slice(&fs::read(state.join("remote-probe.json")).unwrap()).unwrap();
    assert_eq!(poll_state["fixture"]["acks"], json!([id]));
}
