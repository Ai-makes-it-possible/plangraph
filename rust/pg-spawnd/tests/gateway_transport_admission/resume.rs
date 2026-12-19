use super::{binary, marker_script, TempDir};
use serde_json::{json, Value};
use std::{fs, process::Command};

#[path = "resume_checkout.rs"]
mod checkout;

#[test]
fn resume_and_recheck_refuse_invalid_state_prefixes() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let temp = TempDir::new();
    let root = temp.path();
    let adapter = root.join("adapter");
    marker_script(&adapter, "compatibility-called", None);
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "resume fixture").unwrap();
    for native_bridge in [false, true] {
        for inline in [false, true] {
            for verb in ["resume", "recheck"] {
                let mut command = Command::new(binary::spawnd());
                if native_bridge {
                    command.arg("resume-cli");
                } else {
                    command.env("PG_SPAWND_INSTALLED_LAUNCHER", "1");
                }
                command.arg("--state").arg(root);
                if inline {
                    command.arg(OsString::from_vec(b"--st=\xff".to_vec()));
                } else {
                    command.args(["--st"]).arg(OsString::from_vec(vec![255]));
                }
                command.args([verb, "run-fixture"]);
                if verb == "resume" {
                    command.arg("--prompt-file").arg(&prompt);
                }
                let output = command.env("PG_SPAWND_ADAPTER", &adapter).output().unwrap();
                assert_eq!(output.status.code(), Some(2), "{output:?}");
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains("non-UTF-8 argument"),
                    "{output:?}"
                );
            }
        }
    }
    assert!(!root.join("compatibility-called").exists());
}

#[test]
fn installed_remote_resume_projects_the_owners_acknowledged_round() {
    use pg_worker_core::{executable_test_support::write_executable, remote_steps::Plan};
    use std::env;

    if env::var_os("PG_RESUME_FIXTURE_OWNER").is_some() {
        let plan: Plan = serde_json::from_reader(std::io::stdin()).unwrap();
        let [step] = plan.steps.as_slice() else {
            panic!("expected one step")
        };
        let argv = step.argv.as_ref().unwrap();
        assert_eq!(&argv[..3], &["pg-spawnd", "resume-local", "run-fixture"]);
        assert_eq!(argv[3..], ["--state", "/fixture/state"]);
        let request: Value = serde_json::from_str(step.stdin_text.as_ref().unwrap()).unwrap();
        assert_eq!(request["host"], "fixture-owner");
        assert_eq!(request["resume_number"], 3);
        assert_eq!(request["prompt"], "resume fixture");
        assert_eq!(request["session_id"], "fixture-session");
        let receipt = step.receipt.as_ref().unwrap();
        println!("{}", receipt.begin);
        println!(
            "{}",
            json!({"ok":true,"run_id":"run-fixture","resume_number":4,"started":13})
        );
        println!("{}", receipt.end);
        return;
    }

    let temp = TempDir::new();
    let root = temp.path();
    let config = root.join("config");
    fs::create_dir_all(config.join("plangraph")).unwrap();
    let mut registry = json!({"version":1, "self":"fixture-origin", "hosts":[]});
    for (id, transport) in [("fixture-origin", "local"), ("fixture-owner", "ssh")] {
        registry["hosts"].as_array_mut().unwrap().push(json!({
            "id":id, "aliases":[], "transport":transport, "os":"linux", "state_dir":"/fixture/state",
            "caps":{"max_runs":2,"max_sessions":2,"max_writers":1,"max_seats":1,"mem_floor_mb":64},
            "warmup":{"warmup_s":1,"ramp_mb":{}}, "session_mb":32, "roles":["implement"],
            "repos":{"plangraph":{"root":"/fixture/checkout","worktrees_root":"/fixture/worktrees",
                "remote":"origin","import_roots":["src"],"cache_env":{}}},
        }));
    }
    fs::write(config.join("plangraph/hosts.json"), registry.to_string()).unwrap();
    let origin = root.join("state/runs/run-fixture");
    fs::create_dir_all(&origin).unwrap();
    let record = json!({
        "run_id":"run-fixture","host":"fixture-owner","session_id":"fixture-session","cwd":"/fixture/worktree",
        "status":"failed","run_kind":"native-codex","role":"implement","overflow_remote":true,
        "resume_number":3,"started":10,"ended":11,"exit_code":1,"error":"old failure","pid":99,
        "final_head":"0123456789abcdef0123456789abcdef01234567","review":{"head":"0123456789abcdef0123456789abcdef01234567"}
    });
    let path = origin.join("record.json");
    fs::write(&path, record.to_string()).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "resume fixture").unwrap();
    let adapter = root.join("adapter");
    marker_script(&adapter, "compatibility-called", Some(&json!({})));
    write_executable(
        root.join("ssh"),
        r#"#!/bin/sh
test "$6" = fixture-owner || exit 1
shift 6
test "$*" = 'pg-spawnd steps' || exit 1
PG_RESUME_FIXTURE_OWNER=1 exec "$PG_RESUME_TEST_EXE" --exact resume::installed_remote_resume_projects_the_owners_acknowledged_round --nocapture
"#,
    );
    let search = env::join_paths(
        std::iter::once(root.to_owned())
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let output = Command::new(binary::spawnd())
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_ADAPTER", adapter)
        .env("PG_RESUME_TEST_EXE", env::current_exe().unwrap())
        .env("XDG_CONFIG_HOME", &config)
        .env("PATH", search)
        .arg("--state")
        .arg(root.join("state"))
        .args(["resume", "run-fixture", "--prompt-file"])
        .arg(prompt)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let row: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["resume_number"], 4, "{row}");
    assert_eq!(row["started"], 13);
    assert_eq!(row["status"], "running");
    assert_eq!(row["origin_receipt"], true);
    assert_eq!(row["resume_from"]["head"], record["final_head"]);
    for key in ["ended", "pid", "review", "exit_code", "error", "final_head"] {
        assert!(row.get(key).is_none(), "{key}: {row}");
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(),
        row
    );
    assert!(!root.join("compatibility-called").exists());
}

#[test]
fn installed_local_resume_and_recheck_use_the_native_owner_without_python() {
    let root = TempDir::new();
    let state = root.path();
    let adapter = state.join("adapter");
    marker_script(&adapter, "compatibility-called", None);
    let run = state.join("runs/run-fixture");
    fs::create_dir_all(&run).unwrap();
    let record = json!({
        "run_id":"run-fixture", "run_kind":"native-codex", "role":"implement",
        "host":"fixture", "session_id":"fixture", "cwd":state,
        "final_head":"0123456789abcdef0123456789abcdef01234567", "status":"failed", "ended":2,
        "resume_number":3
    });
    let record_path = run.join("record.json");
    fs::write(&record_path, record.to_string()).unwrap();
    let prompt = state.join("brief");
    fs::write(&prompt, "fixture").unwrap();
    for verb in ["resume", "recheck"] {
        let mut command = Command::new(binary::spawnd());
        command
            .arg("--state")
            .arg(state)
            .args([verb, "run-fixture"]);
        if verb == "resume" {
            command.arg("--prompt-file").arg(&prompt);
        }
        let output = command
            .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
            .env("PG_SPAWND_ADAPTER", &adapter)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let refused: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(refused["run_id"], "run-fixture");
        assert_eq!(refused["ok"], false);
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .starts_with("native request unreadable:"),
            "{refused}"
        );
    }
    assert!(!state.join("compatibility-called").exists());
    assert_eq!(fs::read_to_string(record_path).unwrap(), record.to_string());
}
