//! Receipt shape and explicit-worktree dispatch at the daemon MCP boundary.
#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "common/placement.rs"]
mod placement;
use placement::{payload, Fixture};
use serde_json::{json, Value};

#[test]
fn mcp_run_receipts_are_compact_unless_verbose() {
    let mut f = Fixture::new("echo ok", json!("payload"), &[]);
    let args = json!({"prompt":"p","card":{"x":1},"wait_seconds":5});
    let spawned = payload(f.call("spawn", args));
    let id = spawned["run_id"].as_str().unwrap().to_owned();
    let assert_compact = |receipt: &Value| {
        assert_eq!(receipt["run_id"], id);
        assert_eq!(receipt["status"], "completed");
        assert_eq!(receipt["leg"], "leg");
        assert!(receipt["plan"].is_null(), "{receipt}");
        assert!(receipt["wait_cmd"].as_str().unwrap().contains(&id));
        assert!(receipt["record_path"]
            .as_str()
            .unwrap()
            .ends_with("record.json"));
        let text = serde_json::to_string_pretty(receipt).unwrap();
        assert!(text.lines().count() <= 40);
        assert!(text.len() < 2048, "{text}");
    };
    assert_compact(&spawned);
    let verbose_spawn = payload(f.spawn(5.0));
    assert!(verbose_spawn["plan"].is_object(), "{verbose_spawn}");
    let record_path = f.state.path().join("runs").join(&id).join("record.json");
    let mut record: Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    let routing_detail = "entry ".repeat(10_000);
    record["plan"]["fixture_detail"] = json!(routing_detail);
    std::fs::write(record_path, record.to_string()).unwrap();
    for verb in ["status", "result", "cancel"] {
        assert_compact(&payload(f.call(verb, json!({"run_id":id}))));
        let full = payload(f.call(verb, json!({"run_id":id,"verbose":true})));
        assert_eq!(full["plan"]["fixture_detail"], routing_detail);
    }
}

#[test]
fn explicit_writer_checkout_uses_the_cli_placement_owner() {
    let mut f = Fixture::new("exit 7", Value::Null, &[]);
    let cwd = f.state.path().join("checkout");
    let route = f.state.path().join("route");
    std::fs::write(
        route,
        "#!/bin/sh\n[ \"$3\" = spawn ] || exit 2\nprintf '%s' '{\"run_id\":\"run-worktree\",\"status\":\"running\",\"host\":\"worker\"}'\n",
    )
    .unwrap();
    let receipt = payload(f.call(
        "spawn",
        json!({"prompt":"p","card":{"cwd":cwd,"estimate_tokens":200}}),
    ));
    assert_eq!(receipt["run_id"], "run-worktree");
    assert_eq!(receipt["host"], "worker");
}
