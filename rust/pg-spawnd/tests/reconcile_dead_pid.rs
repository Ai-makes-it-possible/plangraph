//! A record whose recorded processes are gone is settled by `ps`, `status` and the reaper.
#![cfg(target_os = "linux")]

use serde_json::{json, Value};
use std::{path::Path, process::Command};

/// Run the reaper CLI against the isolated state.
fn reap(state: &Path) {
    let status = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg("reconcile-supervisors")
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env_remove("HOME")
        .env_remove("XDG_STATE_HOME")
        .status()
        .unwrap();
    assert!(status.success());
}

/// Run one read verb of the daemon binary against isolated state and return its JSON.
fn query(state: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(args)
        .env("HOME", state)
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env_remove("XDG_STATE_HOME")
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{args:?}: {error}: {output:?}"))
}

/// The start tick of this test process, the identity of a live fixture owner.
fn own_start() -> u64 {
    pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), std::process::id())
        .unwrap()
}

/// The PID of a process that has already been waited for.
fn exited_pid() -> u32 {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id();
    assert!(child.wait().unwrap().success());
    pid
}

/// Save a running record with the given identity fields laid over the common ones.
fn save(state: &Path, id: &str, fields: Value) -> Value {
    let mut row = json!({"run_id":id, "status":"running", "role":"implement", "started":1});
    let map = row.as_object_mut().unwrap();
    map.extend(fields.as_object().unwrap().clone());
    let dir = state.join("runs").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    row
}

/// Read a saved record without reconciling it.
fn saved(state: &Path, id: &str) -> Value {
    let file = state.join("runs").join(id).join("record.json");
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

/// Both a supervisor identity and a distinct child identity that no process holds.
fn dead_pair() -> Value {
    json!({"pid":exited_pid(), "pid_start":1,
        "supervisor_pid":exited_pid(), "supervisor_pid_start":1})
}

#[test]
fn dead_pid_ps_and_reap_only_settle_proven_owner() {
    for entry in ["reconcile-supervisors", "ps"] {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        let (me, start) = (std::process::id(), own_start());
        let with = |extra: Value| {
            let mut row = dead_pair();
            let map = row.as_object_mut().unwrap();
            map.extend(extra.as_object().unwrap().clone());
            row
        };
        let dead = save(state, "run-dead", with(json!({"item_key":"demo:A"})));
        // Both numbers are in use again, by a process with another start time.
        save(
            state,
            "run-reused",
            json!({"pid":me, "pid_start":start + 1,
                "supervisor_pid":std::os::unix::process::parent_id(), "supervisor_pid_start":1}),
        );
        let untouched = [
            save(
                state,
                "run-child",
                with(json!({"pid":me, "pid_start":start})),
            ),
            save(
                state,
                "run-supervised",
                with(json!({"supervisor_pid":me, "supervisor_pid_start":start})),
            ),
            save(state, "run-remote", with(json!({"overflow_remote":true}))),
            save(state, "run-mirror", with(json!({"origin_receipt":true}))),
            save(
                state,
                "run-external",
                with(json!({"external_owner":{"pid":me}})),
            ),
        ];
        // One identity, or a real exit result, keeps the earlier verdict.
        save(state, "run-single", json!({"supervisor_pid":exited_pid()}));
        let writer = exited_pid();
        save(
            state,
            "run-writer",
            json!({"run_kind":"native-codex", "pid":writer, "pid_start":1,
                "supervisor_pid":writer, "supervisor_pid_start":1}),
        );
        save(state, "run-result", with(json!({"exit_code":0})));

        if entry == "ps" {
            query(state, &["ps", "--local"]);
        } else {
            reap(state);
        }
        let settled = saved(state, "run-dead");
        for id in ["run-dead", "run-reused"] {
            let row = saved(state, id);
            assert_eq!(row["status"], "stalled", "{entry} {row}");
            assert_eq!(row["reason"], "dead_pid", "{entry} {row}");
            assert!(row["ended"].as_f64().unwrap() > 1.0, "{entry} {row}");
        }
        for field in ["pid", "pid_start", "supervisor_pid", "item_key", "role"] {
            assert_eq!(settled[field], dead[field], "{entry} {field}");
        }
        assert!(
            settled["exit_code"].is_null() && settled["error"].is_null(),
            "{settled}"
        );
        for row in untouched {
            let id = row["run_id"].as_str().unwrap();
            assert_eq!(saved(state, id), row, "{entry} {id}");
        }
        for id in ["run-single", "run-writer"] {
            assert_eq!(saved(state, id)["status"], "failed", "{entry} {id}");
            assert_eq!(saved(state, id)["reason"], "orphaned", "{entry} {id}");
        }
        assert_eq!(saved(state, "run-result")["status"], "completed", "{entry}");
    }
}

#[test]
fn dead_pid_status_first_reconciles_owner() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    save(state, "run-dead", dead_pair());
    save(state, "run-single", json!({"supervisor_pid":exited_pid()}));
    let live = json!({"pid":std::process::id(), "pid_start":own_start()});
    save(state, "run-live", live);
    let status = |id| query(state, &["status", id, "--local"]);
    for id in ["run-dead", "run-single"] {
        for read in ["first", "repeated"] {
            let row = status(id);
            assert_eq!(row["status"], "exited", "{read} {row}");
            assert_eq!(row["reason"], "pid_gone", "{read} {row}");
            assert!(row["ended"].is_number(), "{read} {row}");
        }
    }
    assert_eq!(saved(state, "run-dead")["status"], "stalled");
    assert_eq!(saved(state, "run-dead")["reason"], "dead_pid");
    let waited = query(state, &["wait", "run-dead", "--local"]);
    assert_eq!(waited["status"], "stalled", "{waited}");
    let listed = query(state, &["ps", "--local"]);
    let listed = listed["runs"].as_array().unwrap();
    let dead = listed.iter().find(|row| row["run_id"] == "run-dead");
    assert_eq!(dead.unwrap()["reason"], "dead_pid");
    assert_eq!(status("run-live")["status"], "running");

    // A child whose start time was never saved may be the one still writing the log.
    let log = state.join("live.log");
    std::fs::write(&log, "working\n").unwrap();
    let supervisor_log = state.join("supervisor.log");
    std::fs::write(
        supervisor_log.with_extension("log.pid"),
        exited_pid().to_string(),
    )
    .unwrap();
    save(
        state,
        "run-writing",
        json!({"pid":std::process::id(), "live_log":log, "card":{"stall_min":30},
            "supervisor_stderr_path":supervisor_log}),
    );
    assert_eq!(status("run-writing")["status"], "running");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 60);
    std::fs::File::options()
        .append(true)
        .open(&log)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(status("run-writing")["reason"], "pid_gone");
}
