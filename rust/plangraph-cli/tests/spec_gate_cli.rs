//! `plangraph spec claim` and `plangraph spec starts` ask the Keeper's spec gate.
#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::TcpListener,
    path::Path,
    process::Command,
    sync::mpsc,
    time::Duration,
};

const REPLY: &str = r#"{"epoch":1}"#;

/// A loopback Keeper that passes on each body sent to the gate and answers a spec claim late.
fn keeper() -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (send, asked) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut length = 0;
            let mut known = false;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                let header = header.trim().to_ascii_lowercase();
                known |= header == "authorization: bearer fixture-token";
                if let Some(value) = header.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            if known && line.starts_with("POST /v1/spec_gate?") {
                let body = String::from_utf8(body).unwrap();
                if body.contains("claim_for_spec") {
                    std::thread::sleep(Duration::from_millis(1500));
                }
                send.send(body).unwrap();
            }
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{REPLY}",
                REPLY.len()
            )
            .unwrap();
        }
    });
    (url, asked)
}

/// A `curl` whose time limits run ten times faster, first on the returned search path.
fn hurried_curl(dir: &Path) -> OsString {
    let path = std::env::var_os("PATH").unwrap();
    let curl = std::env::split_paths(&path)
        .map(|entry| entry.join("curl"))
        .find(|file| file.is_file())
        .unwrap();
    let shim = format!(
        r#"#!/bin/sh
count=$#
limit=
for arg in "$@"; do
  if [ -n "$limit" ]; then arg=$(awk "BEGIN {{ print $arg / 10 }}"); limit=; fi
  if [ "$arg" = --max-time ]; then limit=1; fi
  set -- "$@" "$arg"
done
shift "$count"
exec '{}' "$@"
"#,
        curl.display()
    );
    write_executable(dir.join("curl"), shim);
    let first = [dir.to_path_buf()].into_iter();
    std::env::join_paths(first.chain(std::env::split_paths(&path))).unwrap()
}

/// The Keeper answers the spec claim after 15 of the client's seconds: it waits the claim time
/// limit, not the report's ten.
#[test]
fn spec_starts_and_spec_claim_ask_the_gate() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    std::fs::write(&token, "fixture-token").unwrap();
    let path = hurried_curl(dir.path());
    for (args, body) in [
        (vec!["spec", "starts"], json!({"report_hours":24})),
        (
            vec!["spec", "starts", "--hours", "6"],
            json!({"report_hours":6}),
        ),
        (
            vec!["spec", "claim", "demo:BARE"],
            json!({"claim_for_spec":"demo:BARE"}),
        ),
    ] {
        let (url, asked) = keeper();
        // The settings come from the env file, as on an installed host.
        let file = dir.path().join("plangraph.env");
        let settings = format!("PG_URL={url}\nPG_TOKEN_FILE={}\n", token.display());
        std::fs::write(&file, settings).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env("PLANGRAPH_ENV_FILE", &file)
            .env_remove("PG_URL")
            .env_remove("PG_TOKEN_FILE")
            .env("no_proxy", "127.0.0.1")
            .env("PATH", &path)
            .args(&args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}: {result:?}");
        let reply: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(reply["epoch"], 1);
        let asked: Value = serde_json::from_str(&asked.try_recv().unwrap()).unwrap();
        assert_eq!(asked, body);
    }
}
