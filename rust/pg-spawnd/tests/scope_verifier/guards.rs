use super::{claim, send, send_raw, steer, steer_request, verifier, Keeper};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Seek, Write},
    net::TcpListener,
    process::Command,
    time::{Duration, Instant, SystemTime},
};

#[test]
fn oversized_stdin_is_refused_before_parsing_a_valid_prefix() {
    let root = tempfile::tempdir().unwrap();
    let mut input = json!({"parent":"fixture-parent","items":["demo:ONE"]}).to_string();
    input.push_str(&" ".repeat(131_073 - input.len()));
    input.push_str("trailing data");
    let output = send_raw(&mut verifier(root.path()), input.as_bytes());
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("scope verification input is too large"),
        "{output:?}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn local_mcp_scope_uses_the_running_daemon_after_atomic_replacement() {
    let root = tempfile::tempdir().unwrap();
    let state = super::seed_run(root.path());
    let installed = root.path().join("pg-spawnd");
    pg_worker_core::executable_test_support::write_executable(
        &installed,
        fs::read(super::binary::spawnd()).unwrap(),
    );
    let replacement = root.path().join("replacement");
    pg_worker_core::executable_test_support::write_executable(
        &replacement,
        fs::read(std::env::current_exe().unwrap()).unwrap(),
    );
    let socket = super::common::spawnd_socket::private_socket(root.path());
    let keeper = Keeper::serve(vec![("200 OK".into(), claim("demo:ONE", 7, None))]);
    let mut command = Command::new(&installed);
    command
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", "/usr/bin:/bin")
        .args(["serve", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(state);
    keeper.configure(&mut command, root.path());
    let (log, mut daemon) = super::common::ChildGuard::spawn_socket(&mut command, &socket);
    let mut client = super::common::McpClient::connect_daemon(&socket, &mut daemon, &log);
    assert!(client.initialize()["result"].is_object());
    fs::rename(replacement, installed).unwrap();
    let active = fs::read_link(format!("/proc/{}/exe", daemon.child.id())).unwrap();
    assert!(
        active.to_string_lossy().ends_with(" (deleted)"),
        "{active:?}"
    );
    let reply = client.request(
        "tools/call",
        json!({"name":"plangraph_agent_steer","arguments":{
            "run_id":super::RUN,"message":"add scope","add_items":["demo:ONE"],"decision":"D-1"
        }}),
    );
    let receipt: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["ok"], true, "{receipt}");
    assert_eq!(keeper.server.join().unwrap().len(), 1);
}

#[test]
fn legacy_lane_show_claim_and_release_keep_support_for_host_port() {
    use pg_spawnd::lane_claim::Verb;
    if std::env::var_os("SCOPE_LEGACY_TRANSPORT_CHILD").is_some() {
        let call = pg_spawnd::lane_keeper::login().unwrap();
        assert_eq!(call(Verb::Show("demo:ONE")).unwrap()["epoch"], 7);
        assert_eq!(call(Verb::Claim("demo:ONE")).unwrap()["epoch"], 8);
        assert_eq!(
            call(Verb::Release("demo:ONE", 8)).unwrap()["key"],
            "demo:ONE"
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let keeper = Keeper::serve(vec![
        ("200 OK".into(), claim("demo:ONE", 7, None)),
        ("200 OK".into(), json!({"epoch":8})),
        ("200 OK".into(), json!({"key":"demo:ONE"})),
    ]);
    let mut child = Command::new(std::env::current_exe().unwrap());
    keeper.configure(&mut child, root.path());
    let output = child
        .env("PG_URL", keeper.url.strip_prefix("http://").unwrap())
        .env("SCOPE_LEGACY_TRANSPORT_CHILD", "1")
        .args([
            "--exact",
            "guards::legacy_lane_show_claim_and_release_keep_support_for_host_port",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let requests = keeper.server.join().unwrap();
    assert!(requests[0].starts_with("GET /v1/show?"));
    assert!(requests[1].starts_with("POST /v1/claim?"));
    assert!(requests[2].starts_with("POST /v1/release?"));
}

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
    let keeper = Keeper::respond(1, |_| {
        let mut first = claim("demo:ONE", 7, Some("run-parent"));
        let until =
            chrono::DateTime::<chrono::Utc>::from(SystemTime::now() + Duration::from_millis(200));
        first["lease_until"] = json!(until.to_rfc3339());
        std::thread::sleep(Duration::from_millis(250));
        (
            "200 OK".into(),
            json!({"claims":[first, claim("demo:TWO", 8, None)]}),
        )
    });
    let mut command = verifier(root.path());
    keeper.configure(&mut command, root.path());
    let output = send(
        &mut command,
        json!({"parent":"fixture-parent","items":["demo:ONE","demo:TWO"],"evidence_version":1}),
    );
    assert_eq!(keeper.server.join().unwrap().len(), 1);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("demo:ONE"));
}

#[test]
fn released_claim_in_committed_roster_refuses_entire_versioned_reply() {
    let root = tempfile::tempdir().unwrap();
    let keeper = Keeper::respond(1, |request| {
        assert!(request.contains("claim_roster=1"), "{request}");
        assert_eq!(request.matches("key=").count(), 2, "{request}");
        let mut released = claim("demo:ONE", 7, None);
        released["state"] = json!("open");
        released["claimed_by"] = Value::Null;
        (
            "200 OK".into(),
            json!({"claims":[released, claim("demo:TWO", 8, None)]}),
        )
    });
    let mut command = verifier(root.path());
    keeper.configure(&mut command, root.path());
    let output = send(
        &mut command,
        json!({"parent":"fixture-parent","items":["demo:ONE","demo:TWO"],"evidence_version":1}),
    );
    keeper.server.join().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("demo:ONE"));
}

#[test]
fn versioned_verifier_does_not_fall_back_to_full_show() {
    let root = tempfile::tempdir().unwrap();
    let keeper = Keeper::serve(vec![("200 OK".into(), claim("demo:ONE", 7, None))]);
    let mut command = verifier(root.path());
    keeper.configure(&mut command, root.path());
    let output = send(
        &mut command,
        json!({"parent":"fixture-parent","items":["demo:ONE"],"evidence_version":1}),
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("committed claim roster"));
    assert_eq!(keeper.server.join().unwrap().len(), 1);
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
