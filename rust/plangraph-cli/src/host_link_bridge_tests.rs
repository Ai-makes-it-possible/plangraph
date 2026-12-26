use super::{refusal_exit, route};
use pg_worker_core::host_link::WORKER_ALERT_REFUSED_EXIT;
use serde_json::json;

#[test]
fn spawnd_ready_alert_reaches_keeper_without_ssh_host_status() {
    let event = json!({"kind":"alert","rule":"worker-host-daemon-unavailable",
        "host":"worker","recipient":"routing","item_key":"plangraph:SPAWND-HOST-UNIT",
        "event_id":"event-1","down_since":20,"failed_checks":["codex"]});
    let mut sent = None;
    route(
        event.to_string().as_bytes(),
        &|key| (key == "PG_HOST_LINK_SENDER").then(|| "watchdog".to_owned()),
        |message| {
            let msg_id = message["msg_id"].clone();
            sent = Some(message);
            Ok(json!({"row":{"msg_id":msg_id}}))
        },
    )
    .unwrap();
    let body = &sent.unwrap()["body"];
    assert!(body["text"].as_str().unwrap().contains("codex"), "{body}");
    assert!(body.get("worker_host").is_none(), "{body}");
}

#[test]
fn only_permanent_file_payload_refusals_are_quarantinable() {
    for status in [400, 413, 422] {
        assert_eq!(refusal_exit(status, true), WORKER_ALERT_REFUSED_EXIT);
        assert_eq!(refusal_exit(status, false), 1);
    }
    for status in [401, 403, 404, 409, 429, 500, 503] {
        assert_eq!(refusal_exit(status, true), 1);
    }
}

#[test]
fn delivers_train_deploy_failed_event() {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let token_file = state.join("token");
    std::fs::write(&token_file, "secret-token\n").unwrap();
    pg_worker_core::host_link::enqueue_train_deploy_failure(
        state,
        "keeper-host",
        "deploy-apply",
        "",
        "unit failed to start",
        42,
    )
    .unwrap();
    let files: Vec<_> = std::fs::read_dir(state.join("watchdog/outbox"))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert_eq!(files.len(), 1);
    let bytes = std::fs::read(files[0].path()).unwrap();
    let event: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(event["rule"], super::TRAIN_DEPLOY_FAILED);
    let msg_id = event["event_id"].as_str().unwrap().to_owned();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = value.trim().parse().unwrap();
                }
            }
        }
        let mut body = vec![0u8; content_length];
        std::io::Read::read_exact(&mut reader, &mut body).unwrap();
        let posted: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let resp = serde_json::json!({ "row": { "msg_id": posted["msg_id"] } }).to_string();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            resp.len(),
            resp
        );
        std::io::Write::write_all(&mut stream, reply.as_bytes()).unwrap();
        posted
    });

    let url = format!("http://{addr}");
    let token_path = token_file.display().to_string();
    super::run_with(std::io::Cursor::new(&bytes), &|key| match key {
        "PG_URL" => Some(url.clone()),
        "PG_TOKEN_FILE" => Some(token_path.clone()),
        "PG_HOST_LINK_SENDER" => Some("host-keeper".to_owned()),
        _ => None,
    })
    .unwrap();
    let posted = server.join().unwrap();
    assert_eq!(posted["msg_id"], msg_id);
    assert_eq!(posted["to"], "routing");
    assert!(posted["body"]["text"]
        .as_str()
        .unwrap()
        .contains("train deploy deploy-apply failed on keeper-host for unknown at 42"));
}
