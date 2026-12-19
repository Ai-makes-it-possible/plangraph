use super::{binary, fs, json, Value};
use crate::catalog::test_python;
use pg_worker_core::{executable_test_support::write_executable, remote_steps::Plan};
use std::{env, os::unix::fs::symlink, path::Path, process::Output};

const TEST: &str = "resume::checkout::checkout_wsl_resume_preserves_state_and_rejects_old_results";
const PROMPT: &str = r"fix the literal \0 string";
const BEFORE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const AFTER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn before() -> Value {
    json!({"run_id":"run-checkout", "host":"fixture-owner", "run_kind":"native-codex", "role":"implement",
        "cwd":"/fixture/state/runs/run-checkout/worktree", "session_id":"fixture-session",
        "overflow_remote":true,"status":"failed","final_head":BEFORE,"started":1,"ended":2,
        "exit_code":7,"reason":"old failure","status_line":"BLOCKED","result":"old result",
        "review":{"head":BEFORE},"fast_checks":{"head":BEFORE}})
}

/// Run the checkout bridge with a non-login PATH and a fake WSL owner.
#[test]
fn checkout_wsl_resume_preserves_state_and_rejects_old_results() {
    if let Some(owner) = env::var_os("PG_CHECKOUT_RESUME_OWNER") {
        let owner = Path::new(&owner);
        let plan: Plan = serde_json::from_reader(std::io::stdin()).unwrap();
        let [step] = plan.steps.as_slice() else {
            panic!("expected a single owner step")
        };
        let args = step.argv.as_deref().unwrap();
        let counter = owner.join("requests");
        let index = fs::read_to_string(&counter)
            .ok()
            .and_then(|value| value.parse::<u8>().ok())
            .unwrap_or(0);
        fs::write(counter, (index + 1).to_string()).unwrap();
        let latest = match index {
            0 => {
                assert_eq!(
                    args,
                    [
                        "pg-spawnd",
                        "resume-local",
                        "run-checkout",
                        "--state",
                        "/fixture/state"
                    ]
                );
                let request: Value =
                    serde_json::from_str(step.stdin_text.as_deref().unwrap()).unwrap();
                assert_eq!(request["prompt"], PROMPT);
                assert_eq!(request["host"], "fixture-owner");
                assert_eq!(request["cwd"], before()["cwd"]);
                assert_eq!(request["session_id"], "fixture-session");
                assert_eq!(request["final_head"], BEFORE);
                assert_eq!(request["resume_number"], 0);
                json!({"ok":true,"run_id":"run-checkout","resume_number":1,"started":3})
            }
            1..=3 => {
                assert_eq!(&args[args.len() - 2..], ["result", "run-checkout"]);
                if index == 1 {
                    std::process::exit(255);
                }
                if index == 2 {
                    before()
                } else {
                    let mut row = before();
                    row["status"] = json!("completed");
                    row["final_head"] = json!(AFTER);
                    row["started"] = json!(3);
                    row["ended"] = json!(5);
                    row["exit_code"] = json!(0);
                    row["resume_number"] = json!(1);
                    row
                }
            }
            4 => {
                assert_eq!(
                    args,
                    [
                        "pg-spawnd",
                        "resume-local",
                        "run-checkout",
                        "--state",
                        "/fixture/state"
                    ]
                );
                let request: Value =
                    serde_json::from_str(step.stdin_text.as_deref().unwrap()).unwrap();
                assert_eq!(request["recheck"], true);
                assert_eq!(request["prompt"], "");
                assert_eq!(request["final_head"], AFTER);
                assert_eq!(request["resume_number"], 1);
                json!({"ok":true,"run_id":"run-checkout","resume_number":2,"started":6})
            }
            _ => panic!("unexpected owner request"),
        };
        let receipt = step.receipt.as_ref().unwrap();
        println!("{}\n{latest}\n{}", receipt.begin, receipt.end);
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let state = root.join("selected-state");
    let origin = state.join("runs/run-checkout");
    let path = origin.join("record.json");
    let config = root.join("config/plangraph");
    let home = root.join("home");
    for dir in [&origin, &config, &home.join(".local/bin")] {
        fs::create_dir_all(dir).unwrap();
    }
    symlink(binary::spawnd(), home.join(".local/bin/pg-spawnd")).unwrap();
    fs::write(&path, before().to_string()).unwrap();
    let mut registry = json!({"version":1,"self":"fixture-origin","hosts":[]});
    for (id, transport) in [("fixture-origin", "local"), ("fixture-owner", "ssh")] {
        let mut entry = json!({
            "id":id,"aliases":[],"transport":transport,"os":"linux","state_dir":"/fixture/state",
            "caps":{"max_runs":2,"max_sessions":2,"max_writers":1,"max_seats":1,"mem_floor_mb":64},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":32,"roles":["implement"],
            "repos":{"plangraph":{"root":"/fixture/checkout","worktrees_root":"/fixture/worktrees",
                "remote":"origin","import_roots":["src"],"cache_env":{}}},
        });
        if transport == "ssh" {
            entry["wsl_distro"] = json!("Fixture");
            entry["ssh_target"] = json!("fixture-owner");
        }
        registry["hosts"].as_array_mut().unwrap().push(entry);
    }
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    write_executable(
        root.join("ssh"),
        format!(
            r#"#!/bin/sh
test "$6" = fixture-owner || exit 3
shift 6
test "$*" = 'wsl.exe --distribution Fixture --exec pg-spawnd steps' || exit 3
PG_CHECKOUT_RESUME_OWNER="$PG_CHECKOUT_RESUME_ROOT" exec "$PG_CHECKOUT_RESUME_EXE" --exact {TEST} --nocapture
"#
        ),
    );
    let command = || {
        let mut cmd = test_python::command();
        cmd.env("HOME", &home)
            .env("XDG_CONFIG_HOME", config.parent().unwrap())
            .env(
                "PATH",
                env::join_paths([root, Path::new("/usr/bin"), Path::new("/bin")]).unwrap(),
            )
            .env("PG_CHECKOUT_RESUME_ROOT", root)
            .env("PG_CHECKOUT_RESUME_EXE", env::current_exe().unwrap())
            .env_remove("PLANGRAPH_LIFECYCLE_PUBLISHER")
            .env_remove("PG_SPAWND_INSTALLED_LAUNCHER");
        cmd
    };
    let prompt = root.join("resume.md");
    let resume = |body: &str, set_flag: bool| {
        fs::write(&prompt, body).unwrap();
        let mut cmd = command();
        cmd.args(["-m", "plangraph.spawner.cli"]);
        if set_flag {
            cmd.env("PLANGRAPH_SPAWN_STATE", root.join("wrong-state"))
                .arg("--state")
                .arg(&state);
        } else {
            cmd.current_dir(&state)
                .env("PLANGRAPH_SPAWN_STATE", "")
                .env("XDG_STATE_HOME", root.join("wrong-xdg"));
        }
        cmd.args(["resume", "run-checkout", "--prompt-file"])
            .arg(&prompt)
            .output()
            .unwrap()
    };
    let refused = resume("reject an embedded \0 byte", false);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr).trim(),
        "resume prompt must contain between 1 byte and 1 MiB of text"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
        before()
    );
    assert!(!root.join("requests").exists());
    let resumed = read_json(resume(PROMPT, true));
    assert_eq!(resumed["resume_number"], 1);
    assert_eq!(resumed["resume_from"]["head"], BEFORE);
    assert_eq!(resumed["resume_from"]["exit_code"], 7);
    let refresh = || {
        read_json(
            command()
                .env("PLANGRAPH_SPAWN_STATE", &state)
                .args([
                    "-c",
                    r#"
import json
from plangraph.spawner.remote_ps import native_result
from plangraph.spawner.service import SpawnService
service = SpawnService()
updated = native_result(service.result('run-checkout'))
service._save(updated)
print(json.dumps(updated))
"#,
                ])
                .output()
                .unwrap(),
        )
    };
    for _ in 0..2 {
        let running = refresh();
        assert_eq!(running["status"], "running", "{running}");
        assert_eq!(running["remote_query_error"], "host query failed");
        for field in [
            "final_head",
            "ended",
            "exit_code",
            "reason",
            "status_line",
            "result",
            "review",
            "fast_checks",
        ] {
            assert!(running.get(field).is_none(), "{field}: {running}");
        }
    }
    let result = refresh();
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["final_head"], AFTER);
    assert_eq!(result["resume_number"], 1);
    let checked = read_json(
        command()
            .args(["-m", "plangraph.spawner.cli", "--st"])
            .arg(&state)
            .args(["recheck", "run-checkout"])
            .output()
            .unwrap(),
    );
    assert_eq!(checked["resume_number"], 2);
    assert_eq!(checked["resume_from"]["head"], AFTER);
}

fn read_json(output: Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}
