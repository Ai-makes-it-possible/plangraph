use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[path = "../../tests/lane_support/github_api.rs"]
mod github_api;
use github_api::{token_body, write_key, Api};

fn config(key: &Path, api: &str) -> LandApp {
    LandApp {
        key_file: key.display().to_string(),
        installation_id: None,
        api_url: api.into(),
    }
}

fn app(key: &Path, api: &str) -> AppAuth {
    AppAuth::load(
        Path::new("/"),
        Some("4711"),
        &config(key, api),
        "fixture/origin",
    )
    .unwrap()
}

fn refusal(key: &Path) -> String {
    AppAuth::load(
        Path::new("/"),
        Some("4711"),
        &config(key, "https://api.invalid"),
        "fixture/origin",
    )
    .err()
    .expect("the key must be refused")
}

fn key(dir: &Path, name: &str, traditional: bool) -> PathBuf {
    let path = dir.join(name);
    write_key(&path, traditional);
    path
}

/// A line from the middle of the PEM body: it must never show up anywhere.
fn secret_line(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .nth(5)
        .unwrap()
        .into()
}

#[test]
fn unsafe_key_files_are_refused_without_their_content() {
    let dir = tempfile::tempdir().unwrap();
    let good = key(dir.path(), "good.pem", true);
    let secret = secret_line(&good);
    assert!(refusal(&dir.path().join("absent.pem")).contains("is missing"));
    let link = dir.path().join("link.pem");
    std::os::unix::fs::symlink(&good, &link).unwrap();
    assert!(refusal(&link).contains("is a symbolic link"));
    for mode in [0o640, 0o604] {
        fs::set_permissions(&good, fs::Permissions::from_mode(mode)).unwrap();
        let text = refusal(&good);
        assert!(text.contains("readable by group or others"), "{text}");
        assert!(!text.contains(&secret), "{text}");
    }
    assert!(refusal(dir.path()).contains("is not a regular file"));
    let garbage = dir.path().join("garbage.pem");
    fs::write(&garbage, "not-a-key-but-private\n").unwrap();
    fs::set_permissions(&garbage, fs::Permissions::from_mode(0o600)).unwrap();
    let text = refusal(&garbage);
    assert!(text.contains("is not an RSA private key"), "{text}");
    assert!(!text.contains("not-a-key-but-private"), "{text}");
}

#[test]
fn a_key_of_another_user_is_refused() {
    use std::os::unix::fs::MetadataExt;
    let foreign = Path::new("/etc/hosts");
    // SAFETY: geteuid has no arguments and cannot fail.
    if fs::metadata(foreign).unwrap().uid() == unsafe { libc::geteuid() } {
        return;
    }
    assert!(refusal(foreign).contains("is not owned by this user"));
}

#[test]
fn a_missing_id_and_key_are_both_named() {
    let dir = tempfile::tempdir().unwrap();
    let text = AppAuth::load(
        Path::new("/"),
        None,
        &config(&dir.path().join("absent.pem"), "https://api.invalid"),
        "fixture/origin",
    )
    .err()
    .unwrap();
    assert!(text.contains("PLANGRAPH_LAND_APP_ID"), "{text}");
    assert!(text.contains("land_app.key_file"), "{text}");
}

#[test]
fn only_https_or_a_loopback_address_is_an_api() {
    for good in ["https://api.github.com/", "http://127.0.0.1:8080"] {
        assert!(api_base(good).is_ok(), "{good}");
    }
    for bad in [
        "http://api.github.com",
        "http://127.0.0.1.evil.invalid",
        "http://127.0.0.1@evil.invalid",
        "http://127.0.0.1:1@evil.invalid",
        "http://127.0.0.1:port.evil.invalid",
        "ftp://x",
    ] {
        assert!(api_base(bad).is_err(), "{bad}");
    }
}

#[test]
fn the_app_token_is_rs256_backdated_and_at_most_nine_minutes() {
    let dir = tempfile::tempdir().unwrap();
    for traditional in [true, false] {
        let path = key(dir.path(), &format!("k{traditional}.pem"), traditional);
        let app = app(&path, "https://api.invalid");
        let jwt = app.jwt(1_000_000).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let decode = |part: &str| URL_SAFE_NO_PAD.decode(part).unwrap();
        let header: Value = serde_json::from_slice(&decode(parts[0])).unwrap();
        assert_eq!(header["alg"], "RS256");
        let claims: Value = serde_json::from_slice(&decode(parts[1])).unwrap();
        assert_eq!(claims["iat"], 999_940);
        assert_eq!(claims["exp"], 999_940 + 540);
        assert_eq!(claims["iss"], 4711);
        ring::signature::UnparsedPublicKey::new(
            &ring::signature::RSA_PKCS1_2048_8192_SHA256,
            app.key.public().as_ref(),
        )
        .verify(
            format!("{}.{}", parts[0], parts[1]).as_bytes(),
            &decode(parts[2]),
        )
        .unwrap();
    }
}

#[test]
fn a_token_is_cached_and_an_expired_one_is_renewed_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = key(dir.path(), "key.pem", true);
    let api = Api::serve(|line, nth| match line {
        "GET /repos/fixture/origin/installation" => (200, r#"{"id":7}"#.into()),
        "POST /app/installations/7/access_tokens" if nth == 1 => (201, token_body("first", 30)),
        "POST /app/installations/7/access_tokens" => (201, token_body("second", 3600)),
        _ => (404, "{}".into()),
    });
    let mut app = app(&path, &api.url);
    // The first token is inside the renewal margin when it is asked for again.
    let first = app.token().unwrap();
    let second = app.token().unwrap();
    let third = app.token().unwrap();
    assert_eq!(first.redact("first second"), "*** second");
    assert_eq!(second.redact("first second"), "first ***");
    assert_eq!(third.redact("first second"), "first ***");
    let requests = api.requests();
    let lines: Vec<&str> = requests.iter().map(|r| r.line.as_str()).collect();
    assert_eq!(
        lines,
        [
            "GET /repos/fixture/origin/installation",
            "POST /app/installations/7/access_tokens",
            "POST /app/installations/7/access_tokens",
        ]
    );
    assert!(requests
        .iter()
        .all(|r| r.authorization.starts_with("Bearer ")));
    let body: Value = serde_json::from_str(&requests[1].body).unwrap();
    assert_eq!(
        body,
        json!({"repositories": ["origin"],
            "permissions": {"contents": "write", "pull_requests": "read", "metadata": "read"}})
    );
}

#[test]
fn a_bad_answer_fails_once_and_repeats_no_response_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = key(dir.path(), "key.pem", true);
    let api = Api::serve(|line, _| match line {
        "POST /app/installations/9/access_tokens" => (201, token_body("stale-value", -5)),
        _ => (401, r#"{"message":"server-side-text"}"#.into()),
    });
    let mut unknown = app(&path, &api.url);
    let text = unknown.token().unwrap_err();
    assert!(text.contains("HTTP 401"), "{text}");
    assert!(!text.contains("server-side-text"), "{text}");
    let mut expired = app(&path, &api.url);
    expired.installation = Some(9);
    let text = expired.token().unwrap_err();
    assert!(text.contains("already expired"), "{text}");
    assert!(!text.contains("stale-value"), "{text}");
    assert_eq!(api.requests().len(), 2);
}
