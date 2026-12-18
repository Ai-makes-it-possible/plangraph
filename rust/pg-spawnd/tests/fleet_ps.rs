#![cfg(unix)]
mod common;

use common::{ChildGuard, McpClient, TempDir};
use serde_json::{json, Value};
use std::{fs, process::Command};

#[test]
fn rust_mcp_ps_keeps_healthy_remote_rows_with_transport_failures() {
    let state = TempDir::new();
    let config = state.path().join("config");
    fs::create_dir_all(config.join("plangraph")).unwrap();
    fs::write(config.join("plangraph/ps-hosts.json"), r#"{"hosts":[]}"#).unwrap();

    let adapter = state.path().join("adapter");
    let response = json!({"runs":[
        {"host":"missing", "status":"unknown", "reason":"host src missing",
         "error":"HostQueryError (SSH exit 44)"},
        {"host":"slow", "status":"unknown", "reason":"host query failed",
         "error":"TimeoutError"},
        {"host":"healthy", "run_id":"run-healthy", "status":"running"},
    ]});
    pg_worker_core::executable_test_support::write_executable(
        &adapter,
        format!("#!/bin/sh\n[ \"$3\" = ps ] || exit 2\nprintf '%s' '{response}'\n"),
    );
    let socket = state.path().join("socket");
    let child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["serve", "--no-scope", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(state.path())
        .env("XDG_CONFIG_HOME", config)
        .env("PG_SPAWND_ADAPTER", adapter)
        .spawn()
        .unwrap();
    let _guard = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.initialize();
    let reply = client.request(
        "tools/call",
        json!({
            "name": "plangraph_agent_ps",
            "arguments": {},
        }),
    );
    let listing: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(listing, response);
}
