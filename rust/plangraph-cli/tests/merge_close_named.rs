//! Exercise the named pass through the built CLI and its Keeper transport.
#![cfg(unix)]

use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

/// Run the CLI against one HTTP response and capture every request.
fn call(args: &[&str], status: u16, reply: Value) -> (Output, Vec<Value>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let token = temp.path().join("token");
    let env_file = temp.path().join("plangraph.env");
    fs::write(&token, "fixture").unwrap();
    fs::write(&env_file, "").unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("merge-close")
        .args(args)
        .env(
            "PG_URL",
            format!("http://{}", listener.local_addr().unwrap()),
        )
        .env("PG_TOKEN_FILE", token)
        .env("PLANGRAPH_ENV_FILE", env_file)
        .env("NO_PROXY", "*")
        .env_remove("PG_MERGE_CLOSE_REQUIRE_SEATS")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut requests = Vec::new();
    let reply = reply.to_string();
    while cli.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "CLI hung");
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line, "POST /v1/close_merged_auto HTTP/1.1\r\n");
                let mut length = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                requests.push(serde_json::from_slice(&body).unwrap());
                write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("{error}"),
        }
    }
    (cli.wait_with_output().unwrap(), requests)
}

/// Preserve first appearance, make mode explicit and refuse malformed replies.
#[test]
fn named_close_cli_preserves_exact_keys_and_prints_one_row_per_key() {
    for (mode, apply, action) in [
        ("--dry-run", false, "would-close"),
        ("--apply", true, "closed"),
    ] {
        let reply = json!({"scan":"ready","rows":[
            {"key":"demo:A","action":"refused","reason":"missing"},
            {"key":"demo:B","action":action}
        ]});
        let (output, requests) = call(
            &[
                mode,
                "--key",
                "demo:B",
                "--key",
                "demo:A",
                "--key",
                "demo:B",
                "--decision",
                "D-42",
            ],
            200,
            reply,
        );
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            requests,
            [json!({"refresh":{
                "keys":["demo:B","demo:A"], "apply":apply, "decision":"D-42", "require_seats":null
            }})]
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{action}\tdemo:B\nrefused\tdemo:A\tmissing\n")
        );
    }
    for (status, reply) in [
        (
            200,
            json!({"scan":"ready","rows":[{"key":"demo:OTHER","action":"would-close"}]}),
        ),
        (200, json!({"scan":"ready","rows":[]})),
        (
            422,
            json!({"error":"validation","msg":"unsupported request"}),
        ),
    ] {
        let (output, requests) = call(&["--dry-run", "--key", "demo:A"], status, reply);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(requests.len(), 1);
        assert!(output.stdout.is_empty());
    }
}

/// Invalid argv yields a usage error even when transport configuration is absent.
#[test]
fn named_close_cli_rejects_modes_before_transport() {
    let temp = tempfile::tempdir().unwrap();
    let env_file = temp.path().join("plangraph.env");
    fs::write(&env_file, "").unwrap();
    for args in [
        &["--key", "demo:A"][..],
        &["--dry-run", "--dry-run", "--key", "demo:A"],
        &["--apply", "--dry-run", "--key", "demo:A"],
        &["--apply"],
        &["--dry-run", "--key", "A"],
        &["--keeper-scope", "--dry-run", "--key", "demo:A"],
        &["--dry-run", "--key", "demo:A", "--project", "demo"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .arg("merge-close")
            .args(args)
            .env_remove("PG_URL")
            .env_remove("PG_TOKEN_FILE")
            .env("PLANGRAPH_ENV_FILE", &env_file)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?} {output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("usage:"));
    }
}
