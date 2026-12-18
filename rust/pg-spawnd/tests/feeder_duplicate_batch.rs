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
        "status":"queued", "item_keys":["demo:ONE", "demo:TWO"]});
    let record_path = run.join("record.json");
    std::fs::write(&record_path, record.to_string()).unwrap();
    std::fs::write(
        run.join("native-request.json"),
        json!({"record":record, "card":{"push_ref":"refs/heads/lane/fixture"}}).to_string(),
    )
    .unwrap();

    for (card, expected) in [
        (json!({"item_key":"demo:ONE"}), false),
        (json!({"item_keys":["demo:FREE", "demo:TWO"]}), false),
        (json!({"push_ref":"refs/heads/lane/fixture"}), false),
        (json!({"item_key":"demo:FREE"}), true),
    ] {
        let reply = preflight(state.path(), &card);
        assert_eq!(reply["admitted"], expected, "{card}");
        if !expected {
            assert_eq!(reply["error"], "duplicate_batch: run-fixture");
        }
    }
    assert_eq!(
        std::fs::read_to_string(&record_path).unwrap(),
        record.to_string()
    );
    std::fs::write(run.join("native-request.json"), "{").unwrap();
    let reply = preflight(state.path(), &json!({"push_ref":"refs/heads/lane/fixture"}));
    assert_eq!(reply["admitted"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("native request"));
    for unreadable in ["{", r#"{"role":"implement","status":"queued"}"#] {
        std::fs::write(&record_path, unreadable).unwrap();
        let reply = preflight(state.path(), &json!({"push_ref":"refs/heads/lane/fixture"}));
        assert_eq!(reply["admitted"], false, "{reply}");
        assert!(reply["error"].as_str().unwrap().contains("lane_unreadable"));
    }
    std::fs::remove_dir_all(state.path().join("runs")).unwrap();
    std::fs::write(state.path().join("runs"), "unreadable directory").unwrap();
    let reply = preflight(state.path(), &json!({"item_key":"demo:FREE"}));
    assert_eq!(reply["admitted"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("runs directory"));
}

/// Query the same CLI that the feeder calls before placement.
fn preflight(state: &std::path::Path, card: &Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["native-writer-policy", "duplicate-batch"])
        .env("PLANGRAPH_SPAWN_STATE", state)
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
    serde_json::from_slice(&output.stdout).unwrap()
}
