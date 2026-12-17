//! Synthetic transport faults and MCP reads against the real dispatcher.
#![cfg(unix)]

mod common;

use common::ChildGuard;
use pg_worker_core::{executable_test_support::write_executable, run::lifecycle};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
};

const RUN: &str = "run-resumed";

struct Fleet {
    root: common::TempDir,
    response: PathBuf,
    state: PathBuf,
    owner: PathBuf,
}

impl Fleet {
    /// Bind a remote origin receipt to one host on a disposable dispatcher.
    fn new() -> Self {
        let root = common::TempDir::new();
        let response = root.path().join("response.json");
        let state = root.path().join("dispatcher");
        let owner = root.path().join("owner");
        let config = root.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("ps-hosts.json"),
            r#"{"hosts":[{"name":"owner-fixture","target":"fixture"}]}"#,
        )
        .unwrap();
        let fleet = Self {
            root,
            response,
            state,
            owner,
        };
        write_executable(
            fleet.root.path().join("adapter"),
            r#"#!/bin/sh
set -eu
case "$3" in
    runs) printf '%s\n' "$5" > "$FIXTURE_CURSOR"; cat "$FIXTURE_RESPONSE" ;;
    spawn)
        for flag in "$@"; do test "$flag" != --wait || exit 2; done
        cat "$2/runs/run-resumed/record.json"
        ;;
    *) exit 2 ;;
esac
"#,
        );
        publish(
            &fleet.state,
            &json!({
                "run_id":RUN,"role":"implement","host":"owner-fixture","status":"failed",
                "overflow_remote":true,"started":1,"ended":2,"exit_code":1,
                "run_kind":"native-codex","session_id":"fixture-session",
            }),
        );
        fleet
    }

    /// Use the real binary with a fixture transport and private state.
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", self.root.path())
            .env("PATH", "/usr/bin:/bin")
            .env("PG_SPAWND_ADAPTER", self.root.path().join("adapter"))
            .env("FIXTURE_RESPONSE", &self.response)
            .env("FIXTURE_CURSOR", self.root.path().join("cursor.json"))
            .env("PLANGRAPH_SPAWN_STATE", &self.state);
        command
    }

    /// Replay only the owner page associated with the given input cursor.
    fn page(&self, cursor: u64) {
        let page = lifecycle::page(&self.owner, cursor).unwrap();
        self.respond(page);
    }

    /// Supply a response that can represent a gap or an unreachable host.
    fn respond(&self, page: Value) {
        let response = json!({"hosts":{"owner-fixture":page}});
        fs::write(&self.response, response.to_string()).unwrap();
    }

    /// Read a command's JSON, including a terminal failure's record.
    fn query(&self, args: &[&str]) -> Value {
        let output = self
            .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
    }

    /// Read the bookmark actually sent to the transport.
    fn queried_cursor(&self) -> Value {
        serde_json::from_slice(&fs::read(self.root.path().join("cursor.json")).unwrap()).unwrap()
    }

    /// Launch the installed MCP shim against a disposable server.
    fn mcp(&self) -> (ChildGuard, Shim) {
        let socket = self.root.path().join("spawnd.sock");
        let daemon = ChildGuard {
            child: self
                .command(env!("CARGO_BIN_EXE_pg-spawnd"))
                .args(["serve", "--no-scope", "--socket"])
                .arg(&socket)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        };
        drop(common::wait_connect(
            &socket,
            std::time::Duration::from_secs(5),
        ));
        let mut shim = ChildGuard {
            child: self
                .command(env!("CARGO_BIN_EXE_plangraph-spawn"))
                .args(["shim", "--socket"])
                .arg(socket)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        };
        let stdout = BufReader::new(shim.child.stdout.take().unwrap());
        let mut client = Shim {
            process: shim,
            stdout,
        };
        let initialized = client.request(
            "initialize",
            json!({
                "protocolVersion":"2024-11-05", "capabilities":{},
                "clientInfo":{"name":"fixture","version":"1"},
            }),
        );
        assert_eq!(initialized["serverInfo"]["name"], "pg-spawnd");
        client.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        (daemon, client)
    }
}

struct Shim {
    process: ChildGuard,
    stdout: BufReader<ChildStdout>,
}

impl Shim {
    /// Send one line of MCP JSON-RPC and flush it to the shim.
    fn write(&mut self, row: Value) {
        writeln!(self.process.child.stdin.as_mut().unwrap(), "{row}").unwrap();
    }

    /// Read the reply to one request before sending the next.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.write(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}));
        let mut line = String::new();
        assert_ne!(self.stdout.read_line(&mut line).unwrap(), 0);
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert!(reply["result"].is_object(), "{reply}");
        reply["result"].clone()
    }

    /// Decode the shared run view returned by a public MCP tool.
    fn run_tool(&mut self, tool: &str, arguments: Value) -> Value {
        let reply = self.request("tools/call", json!({"name":tool, "arguments":arguments}));
        serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
    }
}

/// Write a durable transition through the production owner journal.
fn publish(state: &Path, record: &Value) {
    let id = record["run_id"].as_str().unwrap();
    let path = state.join("runs").join(id).join("record.json");
    lifecycle::publish(state, &path, record).unwrap();
}

/// Keep the admitted owner while a synthetic gap or outage hides its newer snapshot.
#[test]
fn owner_gap_outage_and_reordered_native_round() {
    let fleet = Fleet::new();
    let old = json!({
        "run_id":RUN,"role":"implement","host":"owner-fixture","status":"failed",
        "run_kind":"native-codex","started":1,"ended":2,"exit_code":1,
    });
    publish(&fleet.owner, &old);
    let mut running = old.clone();
    running["started"] = json!(3);
    running["status"] = json!("running");
    running["resume_number"] = json!(1);
    running.as_object_mut().unwrap().remove("ended");
    running.as_object_mut().unwrap().remove("exit_code");
    publish(&fleet.owner, &running);
    publish(&fleet.owner, &old);
    fleet.page(0);

    let observed = fleet.query(&["status", RUN]);
    assert_eq!(observed["status"], "running");
    assert_eq!(observed["resume_number"], 1);
    assert_eq!(observed["session_id"], "fixture-session");
    assert_eq!(
        fleet.queried_cursor()["hosts"]["owner-fixture"],
        Value::Null
    );

    let mut complete = running;
    complete["status"] = json!("completed");
    complete["ended"] = json!(4);
    complete["exit_code"] = json!(0);
    publish(&fleet.owner, &complete);
    let mut gap = lifecycle::page(&fleet.owner, 3).unwrap();
    gap["rows"][0]["seq"] = json!(5);
    fleet.respond(gap);
    let unknown = fleet.query(&["status", RUN]);
    assert_eq!(unknown["status"], "unknown");
    assert_eq!(unknown["host"], "owner-fixture");
    assert_eq!(unknown["owner_freshness"], "quarantined");
    assert!(unknown["ended"].is_null());
    assert_eq!(fleet.queried_cursor()["hosts"]["owner-fixture"], 3);

    fleet.respond(json!({"error":"host lifecycle query failed"}));
    let unknown = fleet.query(&["ps", "--active"]);
    assert!(unknown["runs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["run_id"] == RUN && row["status"] == "unknown"));

    fleet.page(3);
    let complete = fleet.query(&["wait", RUN, "--timeout", "2"]);
    assert_eq!(complete["status"], "completed");
    assert_eq!(fleet.queried_cursor()["hosts"]["owner-fixture"], 3);
    fleet.page(4);
    assert_eq!(fleet.query(&["ps"])["runs"], json!([]));
}

/// Exercise MCP spawn-with-wait, status, and ps against the same owner cursor.
#[test]
fn owner_mcp_spawn_wait_status_and_ps() {
    let fleet = Fleet::new();
    publish(
        &fleet.state,
        &json!({
            "run_id":RUN,"role":"implement","host":"owner-fixture","status":"running",
            "overflow_remote":true,"started":1,"run_kind":"native-codex",
        }),
    );
    publish(
        &fleet.owner,
        &json!({
            "run_id":RUN,"role":"implement","host":"owner-fixture","status":"completed",
            "started":1,"ended":2,"exit_code":0,"run_kind":"native-codex",
        }),
    );
    fleet.page(0);
    let (_daemon, mut shim) = fleet.mcp();
    let spawned = shim.run_tool(
        "plangraph_agent_spawn",
        json!({
            "prompt":"fixture","card":{"run_kind":"native-codex","repo":fleet.root.path()},
            "wait_seconds":2,"verbose":true,
        }),
    );
    assert_eq!(spawned["status"], "completed");
    assert_eq!(spawned["exit_code"], 0);

    fleet.page(1);
    let status = shim.run_tool(
        "plangraph_agent_status",
        json!({"run_id":RUN,"verbose":true}),
    );
    assert_eq!(status, spawned);
    assert_eq!(
        shim.run_tool("plangraph_agent_ps", json!({}))["runs"],
        json!([])
    );
}

/// An unavailable owner does not erase previously observed active runs from ps.
#[test]
fn owner_only_run_stays_visible_on_outage() {
    let fleet = Fleet::new();
    let id = "run-owneronly";
    publish(
        &fleet.owner,
        &json!({
            "run_id":id,"role":"research","host":"owner-fixture","status":"running","started":1,
        }),
    );
    let status = |rows: Value| {
        rows["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["run_id"] == id)
            .map(|row| row["status"].clone())
            .unwrap_or_default()
    };
    fleet.page(0);
    assert_eq!(status(fleet.query(&["ps", "--active"])), "running");
    fleet.respond(json!({"error":"host lifecycle query failed"}));
    assert_eq!(status(fleet.query(&["ps", "--active"])), "unknown");
}
