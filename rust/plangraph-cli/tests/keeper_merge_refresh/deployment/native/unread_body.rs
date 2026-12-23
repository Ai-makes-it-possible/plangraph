//! A POST answered before its body is read must not turn that body into the next request.
use super::{json, Keeper, Value};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    time::Duration,
};

/// Frame one POST by hand, so the body and its declared framing can disagree.
fn post(route: &str, token: Option<&str>, framing: &str, body: &str) -> String {
    let authorization = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    format!("POST {route} HTTP/1.1\r\nHost: keeper\r\n{authorization}{framing}\r\n\r\n{body}")
}

/// Send raw bytes on one connection, end the sending side and collect every answer.
fn exchange(keeper: &Keeper, request: &str) -> String {
    let mut socket = TcpStream::connect(keeper.base.trim_start_matches("http://")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket.write_all(request.as_bytes()).unwrap();
    socket.shutdown(Shutdown::Write).unwrap();
    let mut reply = Vec::new();
    // A reset after the answer keeps the bytes already received.
    let _ = socket.read_to_end(&mut reply);
    String::from_utf8_lossy(&reply).into_owned()
}

/// Every early POST answer closes, and the next request still gets a JSON refusal.
#[test]
fn an_unread_post_body_never_becomes_the_next_request() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    keeper.start();
    let router = keeper.router.clone();
    let router = Some(router.as_str());
    for (route, token, status) in [
        ("/v1/show", router, 405),
        ("/v1/no_such_verb", router, 404),
        ("/nothing", router, 404),
        ("/v1/health", router, 200),
        ("/v1/claim", None, 401),
    ] {
        let early = exchange(&keeper, &post(route, token, "Content-Length: 2", "{}"));
        assert!(
            early.contains("\r\nConnection: close\r\n"),
            "{route}: {early}"
        );
        let (posted, reply) = keeper.request("POST", route, token, json!({}));
        assert_eq!(posted, status, "{route}: {reply}");
        let (next, refusal) = keeper.request("GET", "/v1/ready", None, Value::Null);
        assert_eq!(
            (next, refusal["error"].as_str()),
            (401, Some("forbidden")),
            "after POST {route}"
        );
    }
    let answered = keeper
        .agent
        .post(format!("{}/v1/claim", keeper.base))
        .header("Authorization", format!("Bearer {}", keeper.router))
        .send_json(json!({"key":"demo:ABSENT"}))
        .unwrap();
    assert!(
        answered.headers().get("connection").is_none(),
        "a POST whose body was read keeps its connection"
    );
}

/// A body the reader did not take in full closes the connection after its one answer.
#[test]
fn a_post_body_not_read_in_full_closes_the_connection() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    keeper.start();
    let next = "GET /v1/health HTTP/1.1\r\nHost: keeper\r\n\r\n";
    for (framing, body) in [
        (
            "Transfer-Encoding: chunked",
            format!("2\r\n{{}}\r\n0\r\n\r\n{next}"),
        ),
        ("Content-Length: two", format!("{{}}{next}")),
        // The sender stops after two of the ten declared bytes.
        ("Content-Length: 10", "{}".to_owned()),
    ] {
        let request = post("/v1/claim", Some(&keeper.router), framing, &body);
        let reply = exchange(&keeper, &request);
        assert!(
            reply.contains("\r\nConnection: close\r\n"),
            "{framing}: {reply}"
        );
        assert_eq!(reply.matches("HTTP/1.1 ").count(), 1, "{framing}: {reply}");
        assert!(!reply.contains("<!DOCTYPE"), "{framing}: {reply}");
    }
}
