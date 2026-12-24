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
