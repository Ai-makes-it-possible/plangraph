use super::{claim, send, steer, steer_request, verifier, Keeper};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Seek, Write},
    net::TcpListener,
    process::Command,
    time::{Duration, Instant, SystemTime},
};

#[test]
fn show_schema_keeps_the_positive_binding_epoch_optional() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../docs/contract/keeper-contract-v1.json"
    ))
    .unwrap();
    let show = &schema["$defs"]["Show"];
    assert_eq!(
        show["properties"]["claim_binding_epoch"],
        json!({"type":"integer","minimum":1})
    );
    assert!(!show["required"]
        .as_array()
        .unwrap()
        .contains(&json!("claim_binding_epoch")));
}

#[test]
fn implicit_and_malformed_urls_fail_before_access_or_network() {
    let root = tempfile::tempdir().unwrap();
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = target.local_addr().unwrap();
    let credential = root.path().join("synthetic-access");
    fs::write(&credential, "fixture-access").unwrap();
    for url in [
        address.to_string(),
        format!("http:/{address}"),
        format!("ftp://{address}"),
        format!("http://{address}/bad path"),
    ] {
        let output = send(
            verifier(root.path())
                .env("PG_URL", url)
                .env("PG_TOKEN_FILE", &credential),
            json!({"parent":"fixture-parent","items":["demo:ONE"],"evidence_version":1}),
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("invalid PG_URL"),
            "{output:?}"
        );
    }
    let output = send(
        verifier(root.path())
            .env("PG_URL", address.to_string())
            .env("PG_TOKEN_FILE", root.path().join("absent")),
        json!({"parent":"fixture-parent","items":["demo:ONE"]}),
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("invalid PG_URL"),
        "{output:?}"
    );
    target.set_nonblocking(true).unwrap();
    assert_eq!(
        target.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn evidence_refuses_an_early_lease_expiring_while_the_roster_is_read() {
    let root = tempfile::tempdir().unwrap();
    let mut first = claim("demo:ONE", 7, Some("run-parent"));
    let until = chrono::DateTime::<chrono::Utc>::from(SystemTime::now() + Duration::from_secs(3));
    first["lease_until"] = json!(until.to_rfc3339());
    let keeper = Keeper::delayed(vec![
        ("200 OK".into(), first, Duration::ZERO),
        (
            "200 OK".into(),
            claim("demo:TWO", 8, None),
            Duration::from_secs(4),
        ),
    ]);
    let mut command = verifier(root.path());
    keeper.configure(&mut command, root.path());
    let output = send(
        &mut command,
        json!({"parent":"fixture-parent","items":["demo:ONE","demo:TWO"],"evidence_version":1}),
    );
    assert_eq!(keeper.server.join().unwrap().len(), 2);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("demo:ONE"));
}

#[test]
fn native_steer_times_out_before_curl_and_unlocks_the_queue() {
    let root = tempfile::tempdir().unwrap();
    let credential = root.path().join("stall");
    assert!(Command::new("mkfifo")
        .arg(&credential)
        .status()
        .unwrap()
        .success());
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut command = steer(root.path());
    command
        .env("PG_URL", format!("http://{}", target.local_addr().unwrap()))
        .env("PG_TOKEN_FILE", credential);
    let mut input = tempfile::tempfile().unwrap();
    writeln!(input, "{}", steer_request()).unwrap();
    input.rewind().unwrap();
    command.stdin(input);
    let output = pg_worker_core::host_command::capture_with_stdin(
        &mut command,
        Instant::now() + Duration::from_secs(34),
    )
    .expect("native queue must release within its verifier budget");
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("timed out"));
    target.set_nonblocking(true).unwrap();
    assert_eq!(
        target.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );

    let keeper = Keeper::serve(vec![("200 OK".into(), claim("demo:ONE", 7, None))]);
    let mut retry = steer(root.path());
    keeper.configure(&mut retry, root.path());
    assert_eq!(
        super::check_reply(&send(&mut retry, steer_request()))["ok"],
        true
    );
    keeper.server.join().unwrap();
}
