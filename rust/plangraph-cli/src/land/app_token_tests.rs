use super::*;
use pg_worker_core::executable_test_support::write_executable_with_mode;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[path = "../../tests/lane_support/github_api.rs"]
mod github_api;
use github_api::{token_body, write_key, Api};

fn config(key: &Path) -> LandApp {
    LandApp {
        key_file: key.display().to_string(),
        issuer: Some("4711".into()),
        installation_id: None,
        api_url: None,
    }
}

/// The App for `fixture/origin` on the forge at `host`.
fn app_at(key: &Path, host: &str) -> AppAuth {
    let url = format!("https://{host}/fixture/origin.git");
    let credentials = AppKey::load(Path::new("/"), &config(key)).unwrap();
    AppAuth::bind(
        credentials,
        TokenAddress::parse(&url).unwrap(),
        &config(key),
    )
    .unwrap()
}

fn app(key: &Path, api: &Api) -> AppAuth {
    app_at(key, api.url.strip_prefix("http://").unwrap())
}

fn refusal(key: &Path) -> String {
    AppKey::load(Path::new("/"), &config(key))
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
        write_executable_with_mode(&good, fs::read(&good).unwrap(), mode);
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
    // SAFETY: geteuid has no arguments and cannot fail.
    let me = unsafe { libc::geteuid() };
    let dir = tempfile::tempdir().unwrap();
    // Root can give its own key away; anybody else opens a file root owns.
    let foreign = if me == 0 {
        let path = key(dir.path(), "given.pem", true);
        std::os::unix::fs::chown(&path, Some(65534), None).unwrap();
        path
    } else {
        PathBuf::from("/etc/hosts")
    };
    assert_ne!(fs::metadata(&foreign).unwrap().uid(), me);
    assert!(refusal(&foreign).contains("is not owned by this user"));
}

#[test]
fn a_missing_issuer_and_key_are_both_named() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = config(&dir.path().join("absent.pem"));
    for unusable in [None, Some(" ".into()), Some("4711 or so".into())] {
        settings.issuer = unusable;
        let text = AppKey::load(Path::new("/"), &settings).err().unwrap();
        assert!(text.contains("land_app.issuer"), "{text}");
        assert!(text.contains("land_app.key_file"), "{text}");
    }
    assert_eq!(issuer(Some("4711")), Some(json!(4711)));
    assert_eq!(issuer(Some("Iv23.client")), Some(json!("Iv23.client")));
}

#[test]
fn the_api_is_the_one_of_the_remotes_forge() {
    for (host, api) in [
        ("github.com", "https://api.github.com"),
        ("GitHub.com", "https://api.github.com"),
        ("forge.invalid", "https://forge.invalid/api/v3"),
        ("forge.invalid:8443", "https://forge.invalid:8443/api/v3"),
        ("team.ghe.com", "https://api.team.ghe.com"),
        ("127.0.0.1:8080", "http://127.0.0.1:8080/api/v3"),
        (
            "127.0.0.1.evil.invalid",
            "https://127.0.0.1.evil.invalid/api/v3",
        ),
    ] {
        assert_eq!(api_base(host, None).unwrap(), api, "{host}");
        assert_eq!(api_base(host, Some(&format!("{api}/"))).unwrap(), api);
    }
    for other in [
        "https://api.github.com",
        "http://forge.invalid/api/v3",
        "https://other.invalid/api/v3",
    ] {
        assert!(api_base("forge.invalid", Some(other)).is_err(), "{other}");
    }
}

#[test]
fn a_remote_with_the_default_port_keeps_its_forges_api() {
    let dir = tempfile::tempdir().unwrap();
    let path = key(dir.path(), "key.pem", true);
    assert_eq!(
        app_at(&path, "github.com:443").api,
        "https://api.github.com"
    );
    assert_eq!(
        app_at(&path, "forge.invalid:443").api,
        "https://forge.invalid/api/v3"
    );
}

#[test]
fn the_app_token_is_rs256_backdated_and_at_most_nine_minutes() {
    let dir = tempfile::tempdir().unwrap();
    for traditional in [true, false] {
        let path = key(dir.path(), &format!("k{traditional}.pem"), traditional);
        let app = app_at(&path, "forge.invalid").app;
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
        "GET /api/v3/repos/fixture/origin/installation" => (200, r#"{"id":7}"#.into()),
        "POST /api/v3/app/installations/7/access_tokens" if nth == 1 => {
            (201, token_body("first", 30))
        }
        "POST /api/v3/app/installations/7/access_tokens" => (201, token_body("second", 3600)),
        _ => (404, "{}".into()),
    });
    let mut app = app(&path, &api);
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
            "GET /api/v3/repos/fixture/origin/installation",
            "POST /api/v3/app/installations/7/access_tokens",
            "POST /api/v3/app/installations/7/access_tokens",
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
        "POST /api/v3/app/installations/9/access_tokens" => (201, token_body("stale-value", -5)),
        _ => (401, r#"{"message":"server-side-text"}"#.into()),
    });
    let mut unknown = app(&path, &api);
    let text = unknown.token().unwrap_err();
    assert!(text.contains("HTTP 401"), "{text}");
    assert!(!text.contains("server-side-text"), "{text}");
    let mut expired = app(&path, &api);
    expired.installation = Some(9);
    let text = expired.token().unwrap_err();
    assert!(text.contains("already expired"), "{text}");
    assert!(!text.contains("stale-value"), "{text}");
    assert_eq!(api.requests().len(), 2);
}
