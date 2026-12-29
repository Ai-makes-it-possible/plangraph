//! Exercise the audit against a loopback server with invented responses.

use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

struct Fixture {
    base: Url,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Fixture {
    /// Respond to a request at a time so redirects and methods are visible to each test.
    fn serve(route: impl Fn(&str, &str) -> String + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/next/", listener.local_addr().unwrap())).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let mut reader = BufReader::new(&stream);
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        let mut args = line.split_ascii_whitespace();
                        let (method, path) = (args.next().unwrap(), args.next().unwrap());
                        let mut header = String::new();
                        loop {
                            header.clear();
                            if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                                break;
                            }
                            assert!(!header.to_ascii_lowercase().starts_with("authorization:"));
                        }
                        stream.write_all(route(method, path).as_bytes()).unwrap();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        });
        Self {
            base,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for Fixture {
    /// Reap the fixture even when an assertion fails.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let finished = self.worker.take().unwrap().join();
        if !thread::panicking() {
            finished.unwrap();
        }
    }
}

/// A complete response with an intentionally recent release modification time.
fn response(status: &str, mime: &str, extra: &str, body: &str) -> String {
    let now = chrono::Utc::now().format("%a, %d %b %Y %H:%M:%S GMT");
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nLast-Modified: {now}\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    )
}

/// A protected deployment needs owner evidence, and observations cannot override exposure.
#[test]
fn connected_reports_protection_and_fails_on_exposure() {
    let serve = |exposed: bool| {
        Fixture::serve(move |method, path| match (method, path) {
            ("GET", "/") => response("302 Found", "", "Location: next/\r\n", ""),
            ("GET", "/referrer") => response("200 OK", "text/html", "", "<a href=/next/>Plan</a>"),
            ("GET", "/next/plan.json" | "/next/batches.json") if exposed => {
                response("200 OK", "application/json", "", "{}")
            }
            ("GET", path) if !path.starts_with("/next/api/") => {
                response("403 Forbidden", "", "", "")
            }
            ("GET", "/next/api/state" | "/next/api/history") | ("POST", _) => {
                response("401 Unauthorized", "", "", "")
            }
            _ => response("405 Method Not Allowed", "", "", ""),
        })
    };
    for exposed in [false, true] {
        let fixture = serve(exposed);
        let mut args = vec![
            fixture.base.to_string(),
            "0123456789".into(),
            "--link".into(),
            fixture.base.join("/referrer").unwrap().to_string(),
        ];
        let mut lines = Vec::new();
        assert_eq!(
            audit(parse(&args).unwrap(), |line| lines.push(line)),
            Ok(!exposed)
        );
        assert_eq!(lines.len(), CHECKS.len());
        assert!(lines
            .iter()
            .any(|line| line.starts_with("start: not testable from here")));
        assert!(lines.iter().any(|line| line.starts_with("old-root: ok")));
        assert!(lines
            .iter()
            .any(|line| line.starts_with("project-links: ok")));
        assert!(lines.iter().any(|line| line.starts_with("answer: ok")));
        if exposed {
            assert!(lines.iter().any(|line| line.starts_with("plan: bad")));
            assert!(lines.iter().any(|line| line.starts_with("batches: bad")));
        }
        args.extend(["--observe".into(), "plan".into()]);
        assert_eq!(run(&args), i32::from(exposed));
        args.push("--retire-old".into());
        assert_eq!(run(&args), 1);
    }
    assert_eq!(run(&[]), 2);
}

#[test]
fn disabled_batches_require_absence_even_with_an_observation() {
    let fixture = Fixture::serve(|_, _| response("403 Forbidden", "", "", ""));
    let directory = tempfile::tempdir().unwrap();
    let args = [
        fixture.base.to_string(),
        "0123456789".into(),
        "--data-dir".into(),
        directory.path().display().to_string(),
        "--batches-off".into(),
        "--observe".into(),
        "batches".into(),
    ];
    for present in [false, true] {
        if present {
            std::fs::write(directory.path().join("batches.json"), "{}").unwrap();
        }
        let mut lines = Vec::new();
        let _ = audit(parse(&args).unwrap(), |line| lines.push(line));
        let expected = if present {
            "batches: bad"
        } else {
            "batches: ok"
        };
        assert!(lines.iter().any(|line| line.starts_with(expected)));
    }
}

/// The same HTTP client reads transitive assets, checks MIME, and refuses redirects and stale data.
#[test]
fn reads_asset_graph_and_owner_data() {
    let fixture = Fixture::serve(|_, path| match path {
        "/next/assets/main.js" => response(
            "200 OK",
            "application/javascript",
            "",
            "import './chunk.js'",
        ),
        "/next/assets/chunk.js" => response("200 OK", "text/javascript", "", "export const x = 1;"),
        "/next/assets/bad.css" => response("200 OK", "text/html", "", "<html>fallback</html>"),
        "/next/assets/redirect.js" => response("302 Found", "", "Location: main.js\r\n", ""),
        _ => response("401 Unauthorized", "", "", ""),
    });
    let site = Site::new(fixture.base.clone());
    let start = |asset| format!(r#"<div id="root"></div><script src="assets/{asset}"></script>"#);
    assert_eq!(
        libraries(&site, start("main.js").as_bytes()),
        Ok("2 assets served".into())
    );
    for (asset, message) in [("bad.css", "200 text/html"), ("redirect.js", "302")] {
        assert!(libraries(&site, start(asset).as_bytes())
            .unwrap_err()
            .contains(message));
    }
    let dir = tempfile::tempdir().unwrap();
    let now = chrono::Utc::now();
    for (name, field) in [
        ("plan.json", "keeper_read_at"),
        ("agents.json", "generated_at"),
    ] {
        for age in [60, FLEET_AGE + 1] {
            let time = now - chrono::Duration::seconds(age);
            let html = json!({field:time.to_rfc3339(), "items":[]});
            std::fs::write(dir.path().join(name), html.to_string()).unwrap();
            let checked = site.data(name, Some(dir.path()));
            if age < FLEET_AGE {
                assert!(checked.unwrap().is_some(), "{name}");
            } else {
                assert!(checked.unwrap_err().contains("limit 900s"), "{name}");
            }
        }
    }
    assert!(site.data("plan.json", None).unwrap().is_none());
}
