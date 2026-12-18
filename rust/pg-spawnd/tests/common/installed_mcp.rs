//! Exercise MCP JSON-RPC through an installed launcher and its daemon.
use crate::common::{wait_connect, ChildGuard};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{ChildStdout, Command, Stdio},
    time::Duration,
};

pub(crate) struct Shim {
    process: ChildGuard,
    stdout: BufReader<ChildStdout>,
}

impl Shim {
    /// Start a disposable daemon, then initialize a client through the installed shim.
    pub(crate) fn start(
        mut daemon: Command,
        mut shim: Command,
        socket: &Path,
    ) -> (ChildGuard, Self) {
        let daemon = ChildGuard {
            child: daemon
                .args(["serve", "--no-scope", "--socket"])
                .arg(socket)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        };
        drop(wait_connect(socket, Duration::from_secs(5)));
        let mut process = ChildGuard {
            child: shim
                .args(["shim", "--socket"])
                .arg(socket)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        };
        let stdout = BufReader::new(process.child.stdout.take().unwrap());
        let mut client = Self { process, stdout };
        let initialized = client.call(
            "initialize",
            json!({
                "protocolVersion":"2024-11-05", "capabilities":{},
                "clientInfo":{"name":"fixture","version":"1"},
            }),
        );
        assert_eq!(initialized["result"]["serverInfo"]["name"], "pg-spawnd");
        client.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        (daemon, client)
    }

    /// Send a JSON-RPC message to the shim.
    fn write(&mut self, row: Value) {
        writeln!(self.process.child.stdin.as_mut().unwrap(), "{row}").unwrap();
    }

    /// Return the reply, including MCP tool errors.
    pub(crate) fn call(&mut self, method: &str, params: Value) -> Value {
        self.write(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}));
        let mut line = String::new();
        assert_ne!(self.stdout.read_line(&mut line).unwrap(), 0);
        serde_json::from_str(&line).unwrap()
    }

    /// Decode the run view returned by a public MCP tool.
    pub(crate) fn run_tool(&mut self, tool: &str, arguments: Value) -> Value {
        let reply = self.call("tools/call", json!({"name":tool, "arguments":arguments}));
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}"));
        serde_json::from_str(text).unwrap()
    }
}
