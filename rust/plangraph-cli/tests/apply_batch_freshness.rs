#![cfg(unix)]

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Duration;

mod apply_batch_support;
use apply_batch_support::{attach_policy, git};

struct Fixture {
    root: tempfile::TempDir,
    checkout: PathBuf,
    origin: PathBuf,
}

impl Fixture {
    /// Build an isolated Git origin and a checkout with the actual Keeper imports.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let origin = root.path().join("origin");
        let checkout = root.path().join("checkout");
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "-b", "main"]);
        git(&origin, &["commit", "--allow-empty", "-m", "initial"]);
        git(root.path(), &["clone", "origin", "checkout"]);
        attach_policy(&checkout);
        let payload = b"fixture batch\n";
        std::fs::write(root.path().join("note"), payload).unwrap();
        std::fs::write(root.path().join("token"), "fixture\n").unwrap();
        let batch = json!({"batch": "fixture", "principal": "router", "source": "note",
            "source_sha256": format!("{:x}", Sha256::digest(payload)),
            "ops": [{"op": "cancel", "key": "plangraph:FIXTURE"}]
        });
        std::fs::write(root.path().join("batch.yaml"), batch.to_string()).unwrap();
        Self {
            root,
            checkout,
            origin,
        }
    }

    /// Run the native preview against the fixture's checkout and supplied endpoint.
    fn run(&self, endpoint: &str, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["apply-batch-dry-run", "--url", endpoint, "--checkout"])
            .arg(&self.checkout)
            .arg(self.root.path().join("batch.yaml"))
            .arg("--token-file")
            .arg(self.root.path().join("token"))
            .args(extra)
            .output()
            .unwrap()
    }
}

#[test]
/// The comparison refreshes the remote ref before counting missing commits.
fn checkout_behind_refuses_unless_allowed() {
    let fixture = Fixture::new();
    let head = git(&fixture.checkout, &["rev-parse", "HEAD"]);
    git(
        &fixture.origin,
        &["commit", "--allow-empty", "-m", "new main"],
    );
    let endpoint = "http://127.0.0.1:0";
    let out = fixture.run(endpoint, &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert!(
        stdout.contains(&head)
            && stdout.contains("behind origin/main: 1")
            && stdout.contains("warning:"),
        "{out:?}"
    );
    let out = fixture.run(endpoint, &["--allow-stale"]);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("plan 1 cancel plangraph:FIXTURE"));
    std::fs::rename(&fixture.origin, fixture.root.path().join("offline-origin")).unwrap();
    let out = fixture.run(endpoint, &[]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(&head) && stdout.contains("unknown, no fetch"),
        "{out:?}"
    );
}

/// Read one bounded HTTP request and send its test response.
fn exchange(listener: &TcpListener, status: &str, reply: &str) -> (String, Vec<u8>) {
    let (mut connection, _) = listener.accept().unwrap();
    connection
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut reader = BufReader::new(&mut connection);
    let mut first_line = String::new();
    reader.read_line(&mut first_line).unwrap();
    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    respond(&mut connection, status, reply);
    (first_line, body)
}

/// Tell the client to reconnect for a separate request.
fn respond(stream: &mut TcpStream, status: &str, reply: &str) {
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
}

#[test]
/// A reachable Keeper vetoes the dry run using its transactional preview verb.
fn reachable_keeper_refusal_is_not_offline_success() {
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let identity = exchange(&listener, "200 OK", r#"{"name":"router","role":"router"}"#);
        let preview = exchange(
            &listener,
            "400 Bad Request",
            r#"{"error":"validation","msg":"op 1 cancel plangraph:FIXTURE: validation rejected by Keeper"}"#,
        );
        (identity, preview)
    });
    let output = fixture.run(&endpoint, &[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("validation rejected by Keeper"),
        "{output:?}"
    );
    let ((identity, _), (preview, body)) = worker.join().unwrap();
    assert!(identity.starts_with("GET /v1/whoami "), "{identity}");
    assert!(preview.starts_with("POST /v1/apply_ops "), "{preview}");
    let request: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["dry_run"], true);
    assert_eq!(request["ops"][0]["key"], "plangraph:FIXTURE");
}

#[test]
/// A successful preview reports Keeper's plan without advancing the apply queue.
fn reachable_keeper_preview_writes_no_queue_line() {
    let fixture = Fixture::new();
    let queue = fixture.root.path().join("queue");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        exchange(&listener, "200 OK", r#"{"name":"router","role":"router"}"#);
        exchange(&listener, "200 OK", r#"{"result":{"applied":1}}"#)
    });
    let output = fixture.run(
        &endpoint,
        &[
            "--preview",
            "--queue-file",
            queue.to_str().unwrap(),
            "--queue-line",
            "fixture preview",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("behind origin/main: 0"), "{stdout}");
    assert!(
        stdout.contains("preview: nothing applied (dry run on the keeper)"),
        "{stdout}"
    );
    assert!(!queue.exists());
    let (_, body) = worker.join().unwrap();
    let request: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["dry_run"], true);
}
