//! An alarm of the publisher that reaches nobody becomes an oversight finding.
use super::{capture, deployment, fs, json, Command, Path, LIMIT};
use std::io::{BufRead, BufReader, Write};

/// The rows an attended session finds open in its inbox.
fn open_rows(root: &Path) -> Vec<serde_json::Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command.args([
        "oversight",
        "inbox",
        "--role",
        "attended-impl",
        "--json",
        "--open",
    ]);
    let out = capture(deployment(&mut command, root), LIMIT).unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    serde_json::from_str(text.split_once('\n').unwrap().1).unwrap()
}

/// An alarm the handler refuses, or that has no handler, waits in the oversight inbox.
#[test]
fn live_page_alarm_that_cannot_be_delivered_is_an_oversight_finding() {
    for handler in [None, Some("false")] {
        let scratch = pg_page_check::Scratch::new().unwrap();
        let root = scratch.path();
        fs::create_dir(root.join("state")).unwrap();
        let stale = |head: &str| {
            fs::write(
                root.join("state/ledger.json"),
                json!({"green_sha": head, "green_since": 1}).to_string(),
            )
            .unwrap();
        };
        let check = |handler: Option<&str>| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
            let run = deployment(command.args(["live-page", "check"]), root);
            if let Some(program) = handler {
                run.env("PLANGRAPH_ALERT_CMD", program);
            }
            assert!(capture(run, LIMIT).unwrap().status.success());
        };

        stale("1111111111111111111111111111111111111111");
        check(handler);
        let rows = open_rows(root);
        assert_eq!(rows.len(), 1, "{handler:?}: {rows:?}");
        let text = rows[0].to_string();
        assert!(text.contains("page stale"), "{text}");
        assert!(text.contains("1111111111"), "{text}");

        // A later alarm that gets through closes the row.
        stale("2222222222222222222222222222222222222222");
        check(Some("true"));
        assert!(open_rows(root).is_empty(), "{handler:?}");
    }
}

/// A keeper that answers one request with an item that already holds `incident`.
fn keeper_holding(incident: String) -> (String, std::thread::JoinHandle<()>) {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let served = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + LIMIT;
        let mut stream = loop {
            match server.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline, "no keeper request");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(error) => panic!("keeper request: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        let mut lines = BufReader::new(&mut stream).lines();
        while !lines.next().unwrap().unwrap().is_empty() {}
        let body = json!({"state":"open","incidents":[{"text":incident}]}).to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    (url, served)
}

/// The incident of a stuck follow waits in the oversight inbox until the keeper holds it.
#[test]
fn live_page_incident_that_the_keeper_does_not_take_is_an_oversight_finding() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    let head = "1111111111111111111111111111111111111111";
    fs::create_dir(root.join("state")).unwrap();
    fs::write(
        root.join("state/ledger.json"),
        json!({"followed_head":head, "behind_since":1}).to_string(),
    )
    .unwrap();
    fs::write(root.join("keeper-token"), "fixture").unwrap();
    let message = format!("plangraph live page follow is stuck on {head} for more than 24 hours without a fresh caught-up comparison with origin/main (stall began at Unix time 1)");
    let follow = |url: &str, token: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        let run = deployment(command.args(["live-page", "follow"]), root).env("PG_URL", url);
        if token {
            run.env("PG_TOKEN_FILE", root.join("keeper-token"));
        }
        assert!(capture(run, LIMIT).unwrap().status.success());
    };

    follow("http://127.0.0.1:1", false);
    let rows = open_rows(root);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let text = rows[0].to_string();
    assert!(text.contains("keeper-incident"), "{text}");
    assert!(text.contains("stall began at Unix time 1"), "{text}");

    let (url, served) = keeper_holding(message);
    follow(&url, true);
    served.join().unwrap();
    assert!(open_rows(root).is_empty());
}

/// A delivered alarm that cannot close its inbox row says that the row may remain.
#[test]
fn live_page_alarm_delivered_without_an_inbox_says_the_row_may_remain() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    fs::create_dir(root.join("state")).unwrap();
    fs::write(
        root.join("state/ledger.json"),
        json!({"green_sha":"1111111111111111111111111111111111111111", "green_since":1})
            .to_string(),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    let run = deployment(command.args(["live-page", "check"]), root)
        .env("PLANGRAPH_ALERT_CMD", "true")
        .env_remove("HOME")
        .env_remove("USERPROFILE");
    let out = capture(run, LIMIT).unwrap();
    assert!(out.status.success(), "{out:?}");
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("may still show this alarm as undelivered: HOME is not set"),
        "{stderr}"
    );
}
