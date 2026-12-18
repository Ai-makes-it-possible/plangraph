use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

/// Feeder preflight reads the selected state and refuses every held batch scope.
#[test]
fn duplicate_batch_preflight_reads_queued_writer_scope() {
    let state = tempfile::tempdir().unwrap();
    let run = state.path().join("runs/run-fixture");
    std::fs::create_dir_all(&run).unwrap();
    let record = json!({"run_id":"run-fixture", "run_kind":"native-codex", "role":"implement",
        "status":"queued", "item_keys":["demo:ONE", "demo:TWO"],
        "push_ref":"refs/heads/lane/fixture"});
    let record_path = run.join("record.json");
    std::fs::write(&record_path, record.to_string()).unwrap();

    for (card, expected) in [
        (json!({"item_key":"demo:ONE"}), false),
        (json!({"item_keys":["demo:FREE", "demo:TWO"]}), false),
        (json!({"push_ref":"refs/heads/lane/fixture"}), false),
        (json!({"item_key":"demo:FREE"}), true),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .args(["native-writer-policy", "duplicate-batch"])
            .env("PLANGRAPH_SPAWN_STATE", state.path())
            .env_remove("PLANGRAPH_SPAWN_ITEM")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{}", json!({"card":card})).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["admitted"], expected, "{card}");
        if !expected {
            assert_eq!(reply["error"], "duplicate_batch: run-fixture");
        }
    }
    assert_eq!(
        std::fs::read_to_string(record_path).unwrap(),
        record.to_string()
    );
}
