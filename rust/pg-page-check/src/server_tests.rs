use super::*;
use std::process::Command;

/// Send a request as a fake browser and read the complete response.
fn request(address: std::net::SocketAddr, method: &str, path: &str, body: &str) -> String {
    let mut wire = TcpStream::connect(address).unwrap();
    wire.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    write!(
        wire,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    wire.read_to_string(&mut reply).unwrap();
    reply
}

/// A valid result ends the check and the server refuses non-artifact paths.
#[test]
fn loopback_accepts_report_only_at_private_path() {
    let mut server = Server::bind().unwrap();
    let address = server.listener.local_addr().unwrap();
    let prefix = server.prefix.clone();
    let scratch = crate::Scratch::new().unwrap();
    fs::write(scratch.path().join("index.html"), "a page").unwrap();
    fs::write(scratch.path().join("private"), "not an artifact").unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for path in [
                "/index.html".into(),
                format!("{prefix}/../private"),
                format!("{prefix}/private"),
            ] {
                assert!(request(address, "GET", &path, "").starts_with("HTTP/1.1 404"));
            }
            assert!(
                request(address, "GET", &format!("{prefix}/index.html"), "").ends_with("a page")
            );
            assert!(request(address, "POST", "/result", "[]").starts_with("HTTP/1.1 404"));
            assert!(
                request(address, "POST", &format!("{prefix}/result"), r#"["fault"]"#)
                    .starts_with("HTTP/1.1 200")
            );
        });
        let mut browser = Command::new("sleep").arg("10").spawn().unwrap();
        let result = server.collect(
            scratch.path(),
            &browser,
            Some(Duration::from_secs(2)),
            |_, _| unreachable!(),
        );
        browser.kill().unwrap();
        browser.wait().unwrap();
        assert_eq!(result.unwrap(), ["fault"]);
    });
}

/// On timeout, report the last step and honor an explicit budget over the project count.
#[test]
fn stalled_probe_reports_last_label() {
    let mut server = Server::bind().unwrap();
    let address = server.listener.local_addr().unwrap();
    let prefix = server.prefix.clone();
    let scratch = crate::Scratch::new().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            assert!(
                request(
                    address,
                    "POST",
                    &format!("{prefix}/progress"),
                    r#"{"label":"opening phase","projects":10}"#
                )
                .starts_with("HTTP/1.1 200")
            );
        });
        let mut browser = Command::new("sleep").arg("10").spawn().unwrap();
        let result = server.collect(
            scratch.path(),
            &browser,
            Some(Duration::from_secs(1)),
            |_, _| unreachable!(),
        );
        browser.kill().unwrap();
        browser.wait().unwrap();
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().ends_with("at opening phase"), "{error}");
    });
}

/// Malformed and oversized reports fail with the report error rather than a later timeout.
#[test]
fn malformed_and_oversized_results_report_the_cause() {
    for (body, expected) in [
        ("not JSON".into(), "malformed probe result"),
        (
            " ".repeat(MAX_REPORT + 1),
            "invalid probe result body length",
        ),
    ] {
        let mut server = Server::bind().unwrap();
        let address = server.listener.local_addr().unwrap();
        let path = format!("{}/result", server.prefix);
        let scratch = crate::Scratch::new().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let mut wire = TcpStream::connect(address).unwrap();
                let _ = write!(
                    wire,
                    "POST {path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            });
            let mut browser = Command::new("sleep").arg("10").spawn().unwrap();
            let result = server.collect(
                scratch.path(),
                &browser,
                Some(Duration::from_secs(2)),
                |_, _| unreachable!(),
            );
            browser.kill().unwrap();
            browser.wait().unwrap();
            assert!(result.unwrap_err().to_string().contains(expected));
        });
    }
}

/// Scratch artifacts stay private and are removed when the check returns.
#[cfg(unix)]
#[test]
fn scratch_permissions_and_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = crate::Scratch::new().unwrap();
    let path = scratch.path().to_owned();
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    fs::write(path.join("index.html"), "fixture page").unwrap();
    drop(scratch);
    assert!(!path.exists());
}
