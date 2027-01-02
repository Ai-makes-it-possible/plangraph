#![cfg(unix)]
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::OpenOptionsExt,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn binary(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_og-memory"));
    command
        .env("XDG_CONFIG_HOME", "/nonexistent/og-memory-fixture")
        .env_remove("OG_MEMORY_BASE_URL")
        .env_remove("OG_MEMORY_TOKEN_FILE");
    command.args(args);
    command
}

#[test]
fn unconfigured_binary_refuses() {
    let output = binary(&["recall", "--scope", "global"]).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stderr, b"HttpUnconfigured\n");
}

#[test]
fn unreadable_token_refuses_without_exposing_path() {
    let output = binary(&["recall", "--scope", "global"])
        .env("OG_MEMORY_BASE_URL", "http://127.0.0.1:1/graphs/local")
        .env("OG_MEMORY_TOKEN_FILE", "/nonexistent/og-memory-token")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stderr, b"HttpConfigurationUnavailable\n");
}

#[test]
fn configured_binary_uses_pinned_http_recall() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/graphs/local", listener.local_addr().unwrap());
    let path = std::env::temp_dir().join(format!("og-binary-token-{}", std::process::id()));
    let token = format!("offline-{}", std::process::id());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    write!(file, "{token}").unwrap();
    let server = thread::spawn(move || {
        for step in 0..3 {
            let (mut stream, headers, body) = receive_request(&listener);
            assert!(headers.starts_with("post /graphs/local/query "));
            assert!(headers.contains(&format!("authorization: bearer {token}\r\n")));
            let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
            if step > 0 {
                assert_eq!(request["snapshot"], "offline-pin");
            }
            let response = if step == 0 {
                r#"{"graph_commit_id":"offline-pin"}"#
            } else {
                r#"{"graph_commit_id":"offline-pin","row_count":0,"rows":[]}"#
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
        }
    });
    let output = binary(&["recall", "--scope", "global"])
        .env("OG_MEMORY_BASE_URL", base)
        .env("OG_MEMORY_TOKEN_FILE", &path)
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    server.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("offline-"));
}

/// The real program reads a project with one left-out record: stdout names its key
/// and the count, no output holds its text, and a write at its slug is refused.
#[test]
fn the_program_leaves_a_refused_record_out_and_refuses_a_write_at_its_slug() {
    let secret = format!("{}{}", "sk-", "privatevalue123");
    let row = |slug: &str, content: &str| {
        serde_json::json!({"project":"global","kind":"Rule","slug":slug,"content":content,
            "version":1,"sourceType":"file","sourcePath":"notes.md","sourceHash":"h1",
            "actor":"builder","relationsJson":"[]"})
    };
    let state = |slug: &str| {
        let receipt = serde_json::json!({"graph_commit_id":"released","created_at":1,
            "graph_manifest_version":1});
        serde_json::json!({"project":"global","kind":"Rule","slug":slug,
            "receiptJson":receipt.to_string(),"superseded":false})
    };
    let records = vec![row("leaked", &secret), row("good", "Good.")];
    let states = vec![state("leaked"), state("good")];
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("token");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    write!(file, "fixture-token").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/graphs/local", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for step in 0..6 {
            let (mut stream, _, _) = receive_request(&listener);
            let response = match step % 3 {
                0 => r#"{"graph_commit_id":"pin"}"#.to_string(),
                1 => serde_json::json!({"graph_commit_id":"pin","row_count":2,"rows":records})
                    .to_string(),
                _ => serde_json::json!({"graph_commit_id":"pin","row_count":2,"rows":states})
                    .to_string(),
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
        }
    });
    let run = |args: &[&str], stdin: &str| {
        let mut child = binary(args)
            .env("OG_MEMORY_BASE_URL", &base)
            .env("OG_MEMORY_TOKEN_FILE", &path)
            .env("XDG_STATE_HOME", root.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let recall = run(&["recall", "--scope", "global"], "");
    let stdout = String::from_utf8_lossy(&recall.stdout).into_owned();
    assert!(recall.status.success(), "{recall:?}");
    assert!(stdout.contains("left out: 1 (Rule/leaked)"), "{stdout}");
    assert!(stdout.contains("Good.") && recall.stderr.is_empty());
    let body = serde_json::json!({"version":1,"project":"global","kind":"Decision","slug":"leaked",
        "content":"Fine.","source":{"type":"file","path":"notes.md","hash":"h1"},
        "actor":"builder","relations":[]});
    let write = run(&["remember", "--scope", "global"], &body.to_string());
    let stderr = String::from_utf8_lossy(&write.stderr).into_owned();
    assert!(!write.status.success());
    assert!(stderr.contains("record left out: the check refuses the record at this slug"));
    for text in [
        &stdout,
        &stderr,
        &String::from_utf8_lossy(&write.stdout).into_owned(),
    ] {
        assert!(!text.contains(&secret), "{text}");
    }
    server.join().unwrap();
}

#[test]
fn checks_retired_mcp_url_without_opening_transport() {
    let ipv6_loopback = format!("http://[{}]:8080", std::net::Ipv6Addr::LOCALHOST);
    for (base, expected) in [
        (None, 0),
        (Some("http://LOCALHOST:8080"), 1),
        (Some("http://127.0.0.1:8080/"), 1),
        (Some(ipv6_loopback.as_str()), 1),
        (Some("http://127.0.0.1:8081"), 0),
        (Some("https://local.example:8080"), 0),
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_og-memory"));
        cmd.arg("check-mcp-url")
            .env_remove("OG_MEMORY_BASE_URL")
            .env_remove("OG_MEMORY_TOKEN_FILE")
            .env_remove("OMNIGRAPH_BASE_URL");
        if let Some(base) = base {
            cmd.env("OMNIGRAPH_BASE_URL", base);
        }
        let result = cmd.output().unwrap();
        assert_eq!(result.status.code(), Some(expected));
        assert!(result.stdout.is_empty());
        if expected == 1 {
            assert_eq!(result.stderr, b"RetiredOmnigraphMcpUrl\n");
        } else {
            assert!(result.stderr.is_empty());
        }
    }
}

fn receive_request(listener: &TcpListener) -> (TcpStream, String, Vec<u8>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "missing HTTP request");
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => panic!("fake server accept failed"),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        headers.push(byte[0]);
    }
    let headers = String::from_utf8(headers).unwrap().to_ascii_lowercase();
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (stream, headers, body)
}

#[test]
fn unconfigured_access_probe_refuses() {
    let output = binary(&["probe-access"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"HttpUnconfigured\n");
}

#[test]
fn access_probe_binary_pins_its_output_contract() {
    let token = format!("fixture-{}", std::process::id());
    let path = std::env::temp_dir().join(format!("og-binary-access-{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    writeln!(file, "{token}").unwrap();
    for (status, body, expected_code, expected_stdout, expected_stderr) in [
        (
            "200 OK",
            r#"{"graph_commit_id":"fixture","row_count":1,"rows":[{"slug":"plangraph"}]}"#,
            0,
            "HealthOk AuthenticatedReadOk plangraph HTTP 0.13\n",
            "",
        ),
        ("401 Unauthorized", token.as_str(), 1, "", "Unauthorized\n"),
        (
            "426 Upgrade Required",
            token.as_str(),
            1,
            "",
            "UnsupportedApi\n",
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/graphs/plangraph", listener.local_addr().unwrap());
        let private_value = token.clone();
        let response_body = body.to_owned();
        let server = thread::spawn(move || {
            let (mut health, headers, body) = receive_request(&listener);
            assert!(headers.starts_with("get /healthz "));
            assert!(!headers.contains("authorization:"));
            assert!(body.is_empty());
            health
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            drop(health);

            let (mut query, headers, body) = receive_request(&listener);
            assert!(headers.starts_with("post /graphs/plangraph/query "));
            assert!(headers.contains(&format!("authorization: bearer {private_value}\r\n")));
            let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["params"]["slug"], "plangraph");
            write!(query, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}", response_body.len()).unwrap();
        });
        let output = binary(&["probe-access"])
            .env("OG_MEMORY_BASE_URL", base)
            .env("OG_MEMORY_TOKEN_FILE", &path)
            .output()
            .unwrap();
        server.join().unwrap();
        assert_eq!(output.status.code(), Some(expected_code));
        assert_eq!(output.stdout, expected_stdout.as_bytes());
        assert_eq!(output.stderr, expected_stderr.as_bytes());
    }
    std::fs::remove_file(path).unwrap();
}

include!("binary_http/writer_integration.rs");

#[test]
fn recall_uses_the_copy_only_during_an_outage() {
    let state = tempfile::tempdir().unwrap();
    let directory = state.path().join("og-memory");
    std::fs::create_dir(&directory).unwrap();
    let snapshot = directory.join("graph-copy.jsonl");
    let previous = concat!(
        "{\"version\":1,\"commit\":\"copied-position\",\"pulled_at_unix\":1}\n",
        "{\"type\":\"MemoryRecord\",\"data\":{\"project\":\"global\",\"kind\":\"Decision\",\"slug\":\"cache-case\",\"content\":\"Fixture decision\",\"version\":1,\"sourceType\":\"file\",\"sourcePath\":\"notes.md\",\"sourceHash\":\"sample\",\"actor\":\"test\",\"relationsJson\":\"[]\"}}\n",
        "{\"type\":\"MemorySavedState\",\"data\":{\"project\":\"global\",\"kind\":\"Decision\",\"slug\":\"cache-case\",\"receiptJson\":\"{\\\"graph_commit_id\\\":\\\"receipt\\\",\\\"created_at\\\":1,\\\"graph_manifest_version\\\":1}\",\"superseded\":false}}\n",
        "{\"baseline\":{\"snapshot_commit_id\":\"copied-position\",\"resume_cursor\":\"fixture-marker\"}}\n"
    );
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&snapshot)
        .unwrap()
        .write_all(previous.as_bytes())
        .unwrap();
    let token = directory.join("token");
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&token)
        .unwrap()
        .write_all(b"fixture")
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/graphs/plangraph", listener.local_addr().unwrap());
    let command = |args: &[&str]| {
        let mut cmd = binary(args);
        cmd.env("XDG_STATE_HOME", state.path())
            .env("OG_MEMORY_BASE_URL", &base)
            .env("OG_MEMORY_TOKEN_FILE", &token);
        cmd
    };
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        for step in 0..4 {
            let (mut stream, headers, _) = receive_request(&listener);
            assert!(headers.starts_with("post /graphs/plangraph/query "));
            let (status, response) = match step {
                0 => ("403 Forbidden", "{}"),
                1 => ("200 OK", r#"{"graph_commit_id":"fresh"}"#),
                _ => (
                    "200 OK",
                    r#"{"graph_commit_id":"fresh","row_count":0,"rows":[]}"#,
                ),
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            )
            .unwrap();
        }
    });
    let args = ["recall", "--scope", "global"];
    let denied = command(&args).output().unwrap();
    assert!(!denied.status.success());
    assert!(denied.stdout.is_empty());
    let healthy = command(&args).output().unwrap();
    assert!(healthy.status.success());
    assert!(healthy.stdout.starts_with(b"saved\n[]"));
    server.join().unwrap();

    let mut child = command(&["remember", "--scope", "global"])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let envelope = br#"{"version":1,"project":"global","kind":"Decision","slug":"pending","content":"Retain this fact","source":{"type":"file","path":"notes.md","hash":"sample"},"actor":"test","relations":[]}"#;
    child.stdin.take().unwrap().write_all(envelope).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8(result.stderr)
        .unwrap()
        .contains("unsynced"));
    let directory_entries = directory
        .join("unsynced")
        .read_dir()
        .unwrap()
        .collect::<Vec<_>>();
    assert_eq!(directory_entries.len(), 1);
    assert_eq!(
        std::fs::read(directory_entries[0].as_ref().unwrap().path()).unwrap(),
        envelope
    );
    assert_eq!(std::fs::read_to_string(&snapshot).unwrap(), previous);

    let stale = command(&args).output().unwrap();
    assert!(stale.status.success(), "{:?}", stale.stderr);
    let output = String::from_utf8(stale.stdout).unwrap();
    assert!(output.starts_with("stale commit=copied-position age_seconds="));
    assert!(output.contains("Fixture decision"));
    let doctor = command(&["doctor"]).output().unwrap();
    assert!(doctor.status.success());
    assert!(String::from_utf8(doctor.stdout)
        .unwrap()
        .contains("commit=copied-position age_seconds="));
}

#[test]
fn snapshot_baseline_uses_the_read_only_graph_export_route() {
    let temp = tempfile::tempdir().unwrap();
    let token = temp.path().join("token");
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&token)
        .unwrap()
        .write_all(b"fixture")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/graphs/plangraph", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, headers, body) = receive_request(&listener);
        assert!(headers.starts_with("post /graphs/plangraph/changes/baseline "));
        assert!(headers.contains("omnigraph-http-api: 0.13\r\n"));
        assert_eq!(body, b"{}");
        let body =
            "{\"baseline\":{\"snapshot_commit_id\":\"fixture\",\"resume_cursor\":\"present\"}}\n";
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let http = og_memory::http::Http::new(&base, &token, Duration::from_secs(30)).unwrap();
    let mut observed = String::new();
    http.graph_baseline()
        .unwrap()
        .read_to_string(&mut observed)
        .unwrap();
    assert!(observed.contains("\"snapshot_commit_id\":\"fixture\""));
    server.join().unwrap();
}

#[test]
fn snapshot_pull_dry_run_has_no_configuration_or_state_dependency() {
    let temp = tempfile::tempdir().unwrap();
    let output = binary(&["snapshot-pull", "--dry-run"])
        .env("XDG_STATE_HOME", temp.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        b"og-memory snapshot-pull dry-run graph=plangraph\n"
    );
    assert_eq!(temp.path().read_dir().unwrap().count(), 0);
}
