#![cfg(target_os = "linux")]
//! The command against a loopback Keeper, the real spawner listing and a launcher record.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;

/// Serve the three Keeper routes and hand each renewal body to the test.
fn keeper(renewals: mpsc::Sender<Value>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut request, mut length, mut line) = (String::new(), 0, String::new());
            reader.read_line(&mut request).unwrap();
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let reply = if request.contains("/v1/whoami") {
                json!({"name":"plan-order","role":"l1"})
            } else if request.contains("/v1/snapshot") {
                let claim = |key: &str| {
                    json!({"key":key,"project":"plangraph","state":"claimed",
                        "claimed_by":"plan-order","epoch":4,"lease_until":"2999-01-01T00:00:00Z"})
                };
                json!({"items":[claim("plangraph:LIVE"), claim("plangraph:DEAD")]})
            } else {
                renewals
                    .send(serde_json::from_slice(&body).unwrap())
                    .unwrap();
                json!({"results":[{"key":"plangraph:LIVE","epoch":4,
                    "lease_until":"2999-01-01T00:00:00Z"}]})
            }
            .to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    url
}

#[test]
fn claim_heartbeat_command_renews_the_item_of_a_live_writer_session() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let sessions = home.join("routing/launch/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    for (name, card, pid) in [
        ("live", "plangraph:LIVE", std::process::id()),
        ("dead", "plangraph:DEAD", u32::MAX - 1),
    ] {
        let record = json!({"name":"writer","session_name":name,"host":"h","card":card,"pid":pid});
        std::fs::write(sessions.join(format!("{name}.json")), record.to_string()).unwrap();
    }
    std::fs::write(home.join("token"), "fixture-token\n").unwrap();
    let config = home.join("projects.toml");
    std::fs::write(&config, "[projects]\nplangraph = \"example/plangraph\"\n").unwrap();
    let (renewals, received) = mpsc::channel();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home)
        .env("ROUTING_STATE_DIR", home.join("routing"))
        .env("PLANGRAPH_SPAWN_STATE", home.join("spawn"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PG_URL", keeper(renewals))
        .env("PG_TOKEN_FILE", home.join("token"))
        .args(["claim-heartbeat", "--once"]);
    // Without the project allowlist nothing is read and nothing is renewed.
    let refused = command.output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stdout).contains("[projects]"));
    assert!(received.try_recv().is_err());
    let output = command
        .env("PLANGRAPH_CLAIM_HEARTBEAT_CONFIG", &config)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!("{}", String::from_utf8_lossy(&output.stderr));
    });
    assert!(output.status.success(), "{report}");
    assert_eq!(
        received.try_recv().unwrap(),
        json!({"claims":[{"key":"plangraph:LIVE","epoch":4}]})
    );
    assert_eq!(report["items"][0]["outcome"], "inactive", "{report}");
    assert_eq!(report["items"][1]["outcome"], "renewed", "{report}");
}
