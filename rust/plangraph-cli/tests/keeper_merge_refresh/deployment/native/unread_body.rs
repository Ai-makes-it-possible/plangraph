//! A POST answered before its body is read must not turn that body into the next request.
use super::{json, Keeper, Value};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    time::Duration,
};

/// Frame one request by hand, so the body and its declared framing can disagree.
fn frame(method: &str, route: &str, token: Option<&str>, framing: &str, body: &str) -> String {
    let authorization = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    format!("{method} {route} HTTP/1.1\r\nHost: keeper\r\n{authorization}{framing}\r\n\r\n{body}")
}

/// Send raw bytes on one connection and collect every answer until the server ends it.
fn exchange(keeper: &Keeper, request: &str, sender_finished: bool) -> String {
    let mut socket = TcpStream::connect(keeper.base.trim_start_matches("http://")).unwrap();
    // A sender that stays open and waits must be answered within two seconds.
    let patience = Duration::from_secs(if sender_finished { 5 } else { 2 });
    socket.set_read_timeout(Some(patience)).unwrap();
    socket.write_all(request.as_bytes()).unwrap();
    if sender_finished {
        socket.shutdown(Shutdown::Write).unwrap();
    }
    let mut reply = Vec::new();
    let ended = socket.read_to_end(&mut reply);
    let reply = String::from_utf8_lossy(&reply).into_owned();
    if let Err(error) = ended {
        assert_eq!(error.kind(), ErrorKind::ConnectionReset, "{error}: {reply}");
    }
    reply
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
        let request = frame("POST", route, token, "Content-Length: 2", "{}");
        let early = exchange(&keeper, &request, true);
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

/// Unread request bytes close the connection after one answer, whatever the method.
#[test]
fn a_request_body_not_read_in_full_closes_the_connection() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    keeper.start();
    let next = "GET /v1/health HTTP/1.1\r\nHost: keeper\r\n\r\n";
    let coded = "Transfer-Encoding: chunked";
    let chunks = format!("2\r\n{{}}\r\n0\r\n\r\n{next}");
    // `pages` counts the HTML error page `http.server` writes for a method Keeper lacks.
    for (method, route, framing, body, status, pages) in [
        ("GET", "/v1/ready", coded, chunks.clone(), 200, 0),
        ("DELETE", "/v1/claim", coded, chunks.clone(), 501, 1),
        ("POST", "/v1/claim", coded, chunks, 400, 0),
        (
            "POST",
            "/v1/claim",
            "Content-Length: two",
            format!("{{}}{next}"),
            400,
            0,
        ),
        // The sender stops after two of the ten declared bytes.
        (
            "POST",
            "/v1/claim",
            "Content-Length: 10",
            "{}".to_owned(),
            400,
            0,
        ),
    ] {
        let request = frame(method, route, Some(&keeper.router), framing, &body);
        let reply = exchange(&keeper, &request, true);
        let case = format!("{method} {framing}: {reply}");
        assert!(reply.starts_with(&format!("HTTP/1.1 {status} ")), "{case}");
        assert!(reply.contains("\r\nConnection: close\r\n"), "{case}");
        assert_eq!(reply.matches("HTTP/1.1 ").count(), 1, "{case}");
        assert_eq!(reply.matches("<!DOCTYPE").count(), pages, "{case}");
    }
}

/// A transfer-coded POST is refused at once, without waiting for any declared length.
#[test]
fn a_transfer_coded_post_is_refused_without_reading_its_body() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    keeper.start();
    for framing in [
        "Content-Length: 100\r\nTransfer-Encoding: chunked",
        "Transfer-Encoding: chunked",
    ] {
        let body = "2\r\n{}\r\n0\r\n\r\n";
        let request = frame("POST", "/v1/claim", Some(&keeper.router), framing, body);
        let reply = exchange(&keeper, &request, false);
        assert!(reply.starts_with("HTTP/1.1 400 "), "{framing}: {reply}");
        assert!(reply.contains("\r\nConnection: close\r\n"), "{reply}");
        assert!(reply.contains("body is not valid JSON"), "{reply}");
    }
}
