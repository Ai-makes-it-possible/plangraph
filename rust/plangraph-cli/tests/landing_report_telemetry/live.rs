//! Use the real authorized Keeper transports against a bounded HTTP fixture.
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::Command,
    time::Duration,
};

/// Serve the existing landing and attempt HTTP requests through the real transports.
pub(super) fn replay_live(fixture: &Value, reject_reader: bool) -> std::process::Output {
    let root = tempfile::tempdir().unwrap();
    let write = |name: &str, data: &[u8]| {
        let path = root.path().join(name);
        std::fs::write(&path, data).unwrap();
        path
    };
    let index = write("trace.json", fixture["index"].to_string().as_bytes());
    for source in ["owners.json", "alerts.json", "stages.json"] {
        let scoped = fixture["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|receipt| receipt["source"] == source)
            .collect::<Vec<_>>();
        write(source, json!(scoped).to_string().as_bytes());
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let facts = fixture.clone();
    let server = std::thread::spawn(move || {
        for n in 0..4 {
            let (mut writer, _) = listener.accept().unwrap();
            writer
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&mut writer);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request = line.clone();
            let mut token = String::new();
            let mut length = 0;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((key, value)) = line.split_once(':') {
                    if key.eq_ignore_ascii_case("authorization") {
                        token = value.trim().to_owned();
                    }
                    if key.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                }
            }
            let body = if n == 3 {
                assert!(request.starts_with("GET /v1/attempts?scope=telemetry&since="));
                assert_eq!(token, "Bearer fixture-reader");
                facts["attempts"].clone()
            } else {
                assert!(request.starts_with("POST /v1/land "));
                assert_eq!(token, "Bearer fixture-router");
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let query: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(query["repo"], "example/repo");
                match query["action"].as_str().unwrap() {
                    "timeline" => facts["landing"][query["batch_key"].as_str().unwrap()].clone(),
                    "show" => facts["landing"][query["pr"].to_string()].clone(),
                    _ => panic!("unexpected action {query}"),
                }
            }
            .to_string();
            let status = if reject_reader && n == 3 {
                "403 Forbidden"
            } else {
                "200 OK"
            };
            write!(writer, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "landing",
            "report",
            "example/repo",
            "--telemetry",
            "--trace",
        ])
        .arg(index)
        .env("PG_URL", format!("http://{address}"))
        .env("NO_PROXY", "127.0.0.1")
        .env("PG_TOKEN_FILE", write("primary", b"fixture-router"))
        .env(
            "PG_TELEMETRY_TOKEN_FILE",
            write("reader", b"fixture-reader"),
        )
        .output()
        .unwrap();
    server.join().unwrap();
    output
}

/// Refuse a missing telemetry reader before attempting any network request.
#[test]
fn telemetry_requires_a_separate_reader_token() {
    let ignored = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(ignored.path(), "fixture-router").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "landing",
            "report",
            "example/repo",
            "--telemetry",
            "--trace",
            "absent.json",
        ])
        .env("PG_URL", "http://127.0.0.1:1")
        .env("PG_TOKEN_FILE", ignored.path())
        .env_remove("PG_TELEMETRY_TOKEN_FILE")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("landing telemetry refused: PG_TELEMETRY_TOKEN_FILE required"));
}
