//! Detached native startup rejects a queued admission before assigning drives or a writer.
#![cfg(target_os = "linux")]

#[path = "../../test_support/build_host.rs"]
mod build_host;
#[path = "common/spawnd_env.rs"]
mod spawnd_env;
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

/// Exercise the native-writer entry point with a busy CPU sample and private launch records.
#[test]
fn native_receiver_proves_only_its_unreserved_capacity_refusal() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let proc = root.join("proc");
    fs::create_dir_all(proc.join("pressure")).unwrap();
    fs::write(proc.join("pressure/cpu"), "some avg60=20.00 total=1\n").unwrap();
    for case in [
        "owned",
        "manual",
        "wrongrun",
        "cancelled",
        "reserved",
        "wrongtick",
    ] {
        let id = format!("run-{case}");
        let dir = root.join("runs").join(&id);
        fs::create_dir_all(&dir).unwrap();
        let record_path = dir.join("record.json");
        let request_path = dir.join(if case == "manual" {
            "request.json"
        } else {
            "native-request.json"
        });
        let record = json!({"run_id":id, "role":"implement", "run_kind":"native-codex",
            "status":"running", "started":1.0, "host":"fixture", "repo":root,
            "item_key":"demo:ONE", "item_keys":["demo:ONE"]});
        let mut saved = record.clone();
        match case {
            "wrongrun" => saved["run_id"] = json!("run-other"),
            "cancelled" => {
                saved["status"] = json!("cancelled");
                saved["ended"] = json!(2.0);
            }
            "reserved" => saved["cargo_build"] = json!({"primary":"fixture-target"}),
            "wrongtick" => {
                let adapter = std::process::id();
                let start =
                    pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), adapter)
                        .unwrap();
                saved["supervisor_pid"] = json!(adapter);
                saved["supervisor_pid_start"] = json!(start + 1);
            }
            _ => (),
        }
        fs::write(&record_path, saved.to_string()).unwrap();
        let card = json!({"lane_admitted":true, "item_keys":["demo:ONE"],
            "claim_epochs":{"demo:ONE":17}, "writer_status_path":root.join("status.txt")});
        fs::write(
            &request_path,
            json!({"record":record, "record_path":record_path,
            "card":card, "prompt":"fixture"})
            .to_string(),
        )
        .unwrap();
        let output = Command::new(spawnd_env::spawnd_binary())
            .env_clear()
            .env("HOME", &root)
            .env("PATH", "/usr/bin:/bin")
            .env("PLANGRAPH_PROC_ROOT", &proc)
            .args(["native-writer", request_path.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{case}: {output:?}");
        let row: Value = serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
        if matches!(case, "owned" | "manual") {
            assert_eq!(output.status.code(), Some(3));
            assert_eq!(row["status"], "refused", "{row}");
            assert_eq!(
                row["reason"].as_str().unwrap().split(':').next(),
                Some("cpu_short")
            );
            let proof = if case == "owned" {
                json!({"demo:ONE":17})
            } else {
                Value::Null
            };
            assert_eq!(row["receiver_capacity_refused"], proof);
            assert_eq!(row["writer_status_path"], card["writer_status_path"]);
            assert!(
                row["ended"].is_number() && row["cargo_build"].is_null() && row["pid"].is_null()
            );
        } else {
            assert_eq!(row, saved, "{case}");
        }
        assert!(!dir.join("worktree").exists());
    }
}

/// Start through the real detached Python adapter, then replay its exact request on idle CPU.
#[test]
fn spawn_adapter_pins_its_pid_and_cannot_replay_the_receiver_refusal() {
    use std::os::unix::fs::symlink;

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let bin = root.join("bin");
    let state = root.join("spawn");
    let proc = root.join("proc");
    let pressure = proc.join("pressure/cpu");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(pressure.parent().unwrap()).unwrap();
    fs::write(&pressure, "some avg60=20.00 total=1\n").unwrap();
    let daemon = spawnd_env::spawnd_binary().canonicalize().unwrap();
    symlink(&daemon, bin.join("pg-spawnd")).unwrap();
    symlink("/usr/bin/git", bin.join("git")).unwrap();
    for tool in ["codex", "cargo"] {
        symlink("/bin/true", bin.join(tool)).unwrap();
    }

    let checkout = test_python::cargo_manifest::manifest_dir().join("../..");
    let host = root.join("host");
    let mut command = test_python::command();
    command.env_clear();
    build_host::configure(&mut command, &host, "fixture", Some(&root.join("build")));
    let registry = host.join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    hosts["hosts"][0]["caps"] = json!({"mem_floor_mb":0});
    hosts["hosts"][0]["warmup"] = json!({"ramp_mb":{"implement":1}});
    fs::write(&registry, hosts.to_string()).unwrap();
    let profile = host.join("configuration/hosts/fixture.toml");
    let previous = fs::read_to_string(&profile).unwrap();
    fs::write(&profile, format!("writer_places = 1\n{previous}")).unwrap();
    let status = root.join("writer-status.txt");
    let card = json!({"repo":repo.path(), "run_kind":"native-codex", "item_key":"demo:ONE",
        "claim_epochs":{"demo:ONE":17}, "writer_status_path":status});
    let output = command
        .current_dir(repo.path())
        .env("HOME", &root)
        .env("PATH", &bin)
        .env("PYTHONPATH", checkout.join("src"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PLANGRAPH_PROC_ROOT", &proc)
        .args(["-m", "plangraph.spawner.cli", "--state"])
        .arg(&state)
        .args(["spawn", "--card", &card.to_string(), "--wait", "30"])
        .arg("Plan item: demo:ONE")
        .output()
        .unwrap();
    let run: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(run["status"], "refused", "{run}");
    let dir = state.join("runs").join(run["run_id"].as_str().unwrap());
    let path = dir.join("record.json");
    let pid = u32::try_from(run["supervisor_pid"].as_u64().unwrap()).unwrap();
    let start = run["supervisor_pid_start"].as_u64().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !pg_spawnd::unix_process::pid_gone(pid, Some(start)) {
        assert!(
            std::time::Instant::now() < deadline,
            "adapter did not exit: {run}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let saved_bytes = fs::read(&path).unwrap();
    let saved: Value = serde_json::from_slice(&saved_bytes).unwrap();
    assert_eq!(saved["exit_code"], 3, "{saved}");
    assert_eq!(saved["receiver_capacity_refused"], card["claim_epochs"]);
    assert_eq!(saved["writer_status_path"], status.to_str().unwrap());
    assert!(saved["pid"].is_null() && saved["cargo_build"].is_null());
    assert!(saved["supervisor_pid"].as_u64().is_some_and(|pid| pid > 1));
    assert!(saved["supervisor_pid_start"]
        .as_u64()
        .is_some_and(|start| start > 0));
    assert_eq!(
        saved["receiver_refusal_adapter"],
        json!({"pid": saved["supervisor_pid"], "start": saved["supervisor_pid_start"]})
    );

    fs::write(&pressure, "some avg60=0.00 total=1\n").unwrap();
    let replay = Command::new(daemon)
        .env_clear()
        .env("HOME", &root)
        .env("PATH", bin)
        .env("PLANGRAPH_PROC_ROOT", proc)
        .arg("native-writer")
        .arg(dir.join("native-request.json"))
        .output()
        .unwrap();
    assert_eq!(replay.status.code(), Some(3), "{replay:?}");
    assert!(String::from_utf8_lossy(&replay.stderr).contains("cpu_short:"));
    assert_eq!(fs::read(&path).unwrap(), saved_bytes);
    assert!(!dir.join("worktree").exists());
}
