use super::{binary, marker_script, TempDir};
use serde_json::{json, Value};
use std::{fs, process::Command};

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
