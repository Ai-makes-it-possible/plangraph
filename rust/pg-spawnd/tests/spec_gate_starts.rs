//! The spawner's writer starts outside a claim ask the Keeper's spec gate (PLAN-CLAIM-GATE).
#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "../../test_support/spec_gate_keeper.rs"]
mod keeper;
use common::{ChildGuard, McpClient, TempDir};
use keeper::{refusing_keeper, REFUSAL};
use serde_json::{json, Value};
use std::{io::Write, path::Path, process::Command, process::Stdio};

/// A spawner command that reaches only the fake Keeper and no host configuration.
fn spawner(dir: &Path, url: &str) -> Command {
    let token = dir.join("token");
    std::fs::write(&token, "fixture-token").unwrap();
    let mut command = Command::new(binary::spawnd());
    command
        .env_remove("PLANGRAPH_SPAWN_ITEM")
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("PG_URL", url)
        .env("PG_TOKEN_FILE", token);
    command
}

/// The one question the gate was sent.
fn question(asked: &std::sync::Mutex<Vec<String>>) -> Value {
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1, "{asked:?}");
    serde_json::from_str(&asked[0]).unwrap()
}

#[test]
fn lane_admission_of_a_native_writer_asks_the_gate() {
    let dir = TempDir::new();
    let (url, asked) = refusing_keeper();
    let mut child = spawner(dir.path(), &url)
        .args(["lane-admit", "--state"])
        .arg(dir.path().join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"prompt":"Plan item: demo:BARE\n","card":{}});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(REFUSAL), "{error}");
    assert_eq!(
        question(&asked),
        json!({"keys":["demo:BARE"],"path":"spawner"})
    );
}

#[test]
fn an_mcp_writer_spawn_asks_the_gate_before_route_and_launch() {
    let state = TempDir::new();
    let (url, asked) = refusing_keeper();
    let socket = state.path().join("socket");
    let routed = state.path().join("routed");
    let route = state.path().join("route");
    pg_worker_core::executable_test_support::write_executable(
        &route,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", routed.display()),
    );
    let child = spawner(state.path(), &url)
        .args(["serve", "--no-scope", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(state.path())
        .env("PG_SPAWND_ADAPTER", &route)
        .spawn()
        .unwrap();
    let _guard = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.initialize();
    let reply: Value = client.request(
        "tools/call",
        json!({"name": "plangraph_agent_spawn", "arguments": {
            "role": "implement", "prompt": "Plan item: demo:BARE\n",
            "card": {"estimate_tokens": 1000}, "wait_seconds": 1}}),
    );
    let message = reply["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    assert!(message.starts_with(REFUSAL), "{reply}");
    assert!(!routed.exists(), "no route may run");
    assert_eq!(
        question(&asked),
        json!({"keys":["demo:BARE"],"path":"spawner"})
    );
}
