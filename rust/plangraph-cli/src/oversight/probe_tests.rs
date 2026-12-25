use super::*;
use std::time::Instant;

/// A keeper that accepts and never answers ends the view at the given limit.
#[test]
fn the_keeper_view_limit_reaches_the_request() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    fs::write(&token, "fixture").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let probe = SystemProbe {
        env: BTreeMap::from([
            ("PG_URL".into(), url),
            ("PG_TOKEN_FILE".into(), token.display().to_string()),
        ]),
    };
    let began = Instant::now();
    assert!(probe
        .keeper_view("v1/alarms", Duration::from_millis(300))
        .is_err());
    assert!(began.elapsed() < Duration::from_secs(5));
}

/// A command that outlasts its limit is ended there, not at the probe's own.
#[test]
fn the_command_limit_ends_the_command() {
    let probe = SystemProbe {
        env: BTreeMap::new(),
    };
    let began = Instant::now();
    assert!(probe
        .run_within("sleep", &["6"], Duration::from_millis(300))
        .is_err());
    assert!(began.elapsed() < Duration::from_secs(5));
}

/// The route check reads the status and body of an unauthenticated request, errors included.
#[test]
fn a_status_request_carries_no_token_and_returns_status_and_body() {
    use std::io::{Read, Write};
    let replies = [
        (200, "up"),
        (401, "denied"),
        (404, "no route POST /x"),
        (405, ""),
    ];
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        replies.map(|(status, body)| {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                let read = stream.read(&mut chunk).unwrap();
                assert!(read > 0, "the request ended early");
                request.extend_from_slice(&chunk[..read]);
            }
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        })
    });
    let probe = SystemProbe {
        env: BTreeMap::from([
            ("PG_URL".into(), url),
            ("PG_TOKEN_FILE".into(), "unused".into()),
        ]),
    };
    for (method, (status, body)) in ["GET", "POST", "POST", "GET"].into_iter().zip(replies) {
        assert_eq!(
            probe.http_status(method, "v1/x"),
            Ok((status, body.to_owned()))
        );
    }
    let seen = server.join().unwrap();
    for (request, method) in seen.iter().zip(["GET", "POST", "POST", "GET"]) {
        assert!(
            request.starts_with(&format!("{method} /v1/x ")),
            "{request}"
        );
        assert!(
            !request.to_ascii_lowercase().contains("authorization"),
            "{request}"
        );
    }
    assert!(probe.http_status("PUT", "v1/x").is_err());
}
