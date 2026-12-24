use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

const LIMIT: Duration = Duration::from_secs(5);
const DATE: &str = "Tue, 24 Nov 2026 12:00:00 GMT";
const KEY: &str = "fixture-key";

/// Serve `reply` to every request and count them. Each has to ask for the health resource with
/// the fixture key as bearer.
fn server(reply: String) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/api/monitoring/health",
        listener.local_addr().unwrap()
    );
    let requests = Arc::new(AtomicUsize::new(0));
    let served = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let head: Vec<String> = std::iter::from_fn(|| lines.next().map(Result::unwrap))
                .take_while(|line| !line.is_empty())
                .map(|line| line.to_ascii_lowercase())
                .collect();
            assert_eq!(head[0], "get /api/monitoring/health http/1.1");
            assert!(
                head.contains(&format!("authorization: bearer {KEY}")),
                "{head:?}"
            );
            served.fetch_add(1, Ordering::SeqCst);
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    (url, requests)
}

fn http(status: &str, extra: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn bound(url: &str, key_file: &std::path::Path) -> BTreeMap<String, Gateway> {
    let gateway = Gateway {
        url: url.to_owned(),
        credential: Some(key_file.to_owned()),
    };
    BTreeMap::from([("one".to_owned(), gateway)])
}

#[test]
fn an_address_that_is_not_configured_is_refused_before_the_key_file_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let (configured, asked) = server(http("200 OK", "", "{}"));
    let (other, strayed) = server(http("200 OK", "", "{}"));
    // A key file that cannot be read answers for itself, so this cause shows it was not opened.
    let gateways = bound(&configured, &dir.path().join("absent"));
    assert_eq!(get(&other, LIMIT, &gateways).unwrap_err(), NOT_CONFIGURED);
    assert_eq!(
        get(&configured, LIMIT, &gateways).unwrap_err(),
        NO_CREDENTIAL
    );
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    assert_eq!(strayed.load(Ordering::SeqCst), 0);
}

#[cfg(unix)]
#[test]
fn a_configured_gateway_answers_with_its_status_and_body_and_never_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("key");
    pg_worker_core::run::record_io::atomic_write_private(&key_file, b"fixture-key\n").unwrap();
    let dated = format!("Date: {DATE}\r\n");
    for (status, code) in [
        ("200 OK", 200),
        ("401 Unauthorized", 401),
        ("500 Internal Server Error", 500),
    ] {
        let (url, requests) = server(http(status, &dated, "{\"windows\":[]}"));
        let answer = get(&url, LIMIT, &bound(&url, &key_file)).unwrap();
        assert_eq!(answer.status, code);
        assert_eq!(answer.body, "{\"windows\":[]}");
        assert_eq!(answer.date.as_deref(), Some(DATE));
        assert!(!format!("{answer:?}").contains(KEY));
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }
    // A redirect is not followed, and a gateway that does not answer is a named cause.
    let (target, followed) = server(http("200 OK", "", "{}"));
    let location = format!("Location: {target}\r\n");
    let (url, requests) = server(http("302 Found", &location, "{}"));
    let redirected = get(&url, LIMIT, &bound(&url, &key_file));
    assert!(redirected.map_or(true, |answer| answer.status == 302));
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(followed.load(Ordering::SeqCst), 0);
    let huge = "x".repeat(MAX_BODY as usize + 1);
    let (url, _) = server(http("200 OK", "", &huge));
    let refused = get(&url, LIMIT, &bound(&url, &key_file)).unwrap_err();
    assert_eq!(refused, NO_ANSWER);
    assert!(!refused.contains(KEY));
}

#[cfg(not(unix))]
#[test]
fn without_unix_mode_bits_no_key_file_is_read_and_no_gateway_asked() {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("key");
    std::fs::write(&key_file, KEY).unwrap();
    let (url, requests) = server(http("200 OK", "", "{}"));
    let refused = get(&url, LIMIT, &bound(&url, &key_file)).unwrap_err();
    assert_eq!(refused, NO_CREDENTIAL);
    assert_eq!(requests.load(Ordering::SeqCst), 0);
    assert_eq!(host_key_cause(), Some(NO_CREDENTIAL));
}
