use super::*;
use pg_worker_core::{
    health::{Row, State},
    health_until::fold_with_provider,
    hosts::Role,
};
use serde_json::json;
use std::{
    cell::Cell,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::atomic::{AtomicUsize, Ordering},
};

const DATE: &str = "Tue, 24 Nov 2026 12:00:00 GMT";

fn start() -> i64 {
    reset::http_date(DATE).unwrap() as i64
}

fn answer(body: Value, date: Option<&str>, received: i64) -> Option<Response> {
    Some(Response {
        body: body.to_string(),
        date: date.map(str::to_owned),
        received,
    })
}

fn window(model: &str, until: &str) -> Value {
    json!({"windows":[{"models":[model],"rateLimitedUntil":until}]})
}

fn minutes(n: u64) -> Duration {
    TTL * n as u32
}

fn limit<'a>(snapshot: Option<&'a Snapshot>, model: &str) -> &'a ProviderState {
    &snapshot.unwrap()[&Source::Window(model.to_owned())]
}

/// Serve `answers` in order as whole HTTP responses and count the requests.
fn server(answers: Vec<String>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/api/monitoring/health",
        listener.local_addr().unwrap()
    );
    let requests = Arc::new(AtomicUsize::new(0));
    let served = requests.clone();
    std::thread::spawn(move || {
        for (stream, reply) in listener.incoming().zip(answers) {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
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

#[test]
fn health_reader_anchors_provider_observations_and_expires_cache() {
    let now = start();
    let mut reader = Reader::default();
    // An absolute time three days out is converted through the response date and stays there.
    let three_days = window("m", "2026-11-27T12:00:00Z");
    let first = limit(
        reader.read(minutes(0), || answer(three_days.clone(), Some(DATE), now)),
        "m",
    )
    .clone();
    assert_eq!((first.until, first.observed_s), (Some(now + 259_200), now));
    // Inside the minute nothing is read again.
    reader.read(TTL - Duration::from_secs(1), || panic!("cached"));
    let later = Some("Tue, 24 Nov 2026 12:01:00 GMT");
    let second = reader.read(minutes(1), || answer(three_days.clone(), later, now + 60));
    assert_eq!(limit(second, "m"), &first);
    // A changed time is a new observation; a cleared and reopened one too.
    let moved = window("m", "2026-11-28T12:00:00Z");
    let changed = reader.read(minutes(2), || answer(moved.clone(), Some(DATE), now + 120));
    assert_eq!(limit(changed, "m").observed_s, now + 120);
    let cleared = reader.read(minutes(3), || {
        answer(json!({"windows":[]}), None, now + 180)
    });
    assert!(cleared.unwrap().is_empty());
    let reopened = reader.read(minutes(4), || answer(moved.clone(), Some(DATE), now + 240));
    assert_eq!(limit(reopened, "m").observed_s, now + 240);

    // A failed or unreadable read says nothing, and the value that returns keeps its first sight.
    for (turn, bad) in [
        None,
        Some(Response {
            body: "not json".into(),
            date: None,
            received: now,
        }),
        answer(json!({"other": 1}), None, now),
        answer(json!({"windows": "all"}), None, now),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(reader.read(minutes(5 + turn as u64), || bad).is_none());
        // The failed attempt also holds the next read back for its minute.
        reader.read(minutes(5 + turn as u64) + Duration::from_secs(59), || {
            panic!("cached failure")
        });
    }
    let back = reader.read(minutes(9), || answer(moved, Some(DATE), now + 240));
    assert_eq!(limit(back, "m").observed_s, now + 240);

    // Without a date an absolute time is unusable: a no-time episode, anchored once.
    let mut reader = Reader::default();
    let body = window("m", "2026-11-27T12:00:00Z");
    for turn in 0..2 {
        let read = reader.read(minutes(turn), || {
            answer(body.clone(), None, now + 60 * turn as i64)
        });
        let state = limit(read, "m");
        assert_eq!((state.until, state.observed_s), (None, now));
        assert_eq!(deadline(state), now + 86_400);
    }

    // A breaker's countdown is relative to the receipt and unchanged within its rounding.
    let mut reader = Reader::default();
    let breakers = |ms: i64| {
        json!({"circuitBreakers":[
            {"name":"p","state":"OPEN","retryAfterMs":ms},
            {"name":"half","state":"HALF_OPEN","retryAfterMs":ms},
            {"name":"q","state":"OPEN","changedAt":(now - 600) * 1000}]})
    };
    let read = reader
        .read(minutes(0), || answer(breakers(3_600_000), None, now))
        .unwrap()
        .clone();
    assert_eq!(read[&Source::Breaker("p".into())].until, Some(now + 3600));
    assert_eq!(read[&Source::Breaker("q".into())].observed_s, now - 600);
    assert!(!read.contains_key(&Source::Breaker("half".into())));
    let again = reader.read(minutes(1), || answer(breakers(3_539_000), None, now + 60));
    let again = &again.unwrap()[&Source::Breaker("p".into())];
    assert_eq!((again.until, again.observed_s), (Some(now + 3600), now));

    // At expiry the fold turns half open on the cached value, with no further read.
    let calls = Cell::new(0);
    let mut reader = Reader::default();
    let short = window("m", "2026-11-24T12:00:30Z");
    let read = reader.read(minutes(0), || {
        calls.set(calls.get() + 1);
        answer(short, Some(DATE), now)
    });
    let state = limit(read, "m").clone();
    let fold = |at| fold_with_provider("m", "m", Role::Implement, &[] as &[Row], at, Some(&state));
    assert_eq!(fold(now).state, State::Open);
    assert_eq!(fold(now + 30).state, State::HalfOpen);
    assert_eq!(calls.get(), 1);

    over_http(&body);
    single_flight();
}

/// The production read: refusals and redirects are no answer, and gateways do not share state.
fn over_http(body: &Value) {
    let dated = format!("Date: {DATE}\r\n");
    for refused in [
        http("401 Unauthorized", "", "{}"),
        http("500 Internal Server Error", "", "{}"),
        http("302 Found", "Location: http://127.0.0.1:1/\r\n", "{}"),
    ] {
        let (url, requests) = server(vec![refused]);
        assert!(fetch(&url, "k").is_none());
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }
    let (url, _) = server(vec![http("200 OK", &dated, &body.to_string())]);
    let response = fetch(&url, "k").unwrap();
    assert_eq!(response.date.as_deref(), Some(DATE));
    assert!(parse(&response).is_some());

    let dir = tempfile::tempdir().unwrap();
    let credential = dir.path().join("key");
    pg_worker_core::run::record_io::atomic_write_private(&credential, b"fixture-key\n").unwrap();
    let limited = window("m", "2027-01-01T00:00:00Z").to_string();
    let gateway = |answer: String| {
        let (url, requests) = server(vec![answer]);
        let credential = credential.clone();
        (Gateway { url, credential }, requests)
    };
    let (one, first) = gateway(http("200 OK", &dated, &limited));
    let (two, _) = gateway(http("200 OK", &dated, "{\"windows\":[]}"));
    assert!(snapshot("one", &one)
        .unwrap()
        .contains_key(&Source::Window("m".into())));
    assert!(snapshot("two", &two).unwrap().is_empty());
    assert!(snapshot("one", &one).is_some());
    assert_eq!(first.load(Ordering::SeqCst), 1);
}

fn single_flight() {
    let reader = Arc::new(Mutex::new(Reader::default()));
    let reads = Arc::new(AtomicUsize::new(0));
    let callers: Vec<_> = (0..8)
        .map(|_| {
            let (reader, reads) = (reader.clone(), reads.clone());
            std::thread::spawn(move || {
                reader
                    .lock()
                    .unwrap()
                    .read(Duration::ZERO, || {
                        reads.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(50));
                        answer(json!({"windows":[]}), None, start())
                    })
                    .is_some()
            })
        })
        .collect();
    assert!(callers.into_iter().all(|caller| caller.join().unwrap()));
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}
