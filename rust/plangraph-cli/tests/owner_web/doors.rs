//! Who reaches the service at all, and who may write through it.
use super::support::{answer, config_text, own_uid, secret, send, uuid, Request, Web};
use plangraph_cli::owner_web::Config;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn save() -> Request {
    answer(1, "demo:ASK", &["a"], "", 0)
}

#[test]
fn writes_need_the_owner_through_the_proxy() {
    let web = Web::new();
    let huge = "x".repeat(9000);
    let refused: Vec<(&str, u16, Request)> = vec![
        ("no login", 401, save().without("Remote-User")),
        ("empty login", 401, save().with("Remote-User", "")),
        ("two logins", 401, save().add("Remote-User", "owner")),
        ("another login", 403, save().with("Remote-User", "guest")),
        (
            "login in another case",
            403,
            save().with("Remote-User", "Owner"),
        ),
        (
            "foreign origin",
            403,
            save().with("Origin", "https://other.example.invalid"),
        ),
        (
            "origin with a suffix",
            403,
            save().with("Origin", "https://plan.example.invalid.evil.invalid"),
        ),
        ("null origin", 403, save().with("Origin", "null")),
        ("missing origin", 403, save().without("Origin")),
        (
            "two origins",
            403,
            save().add("Origin", "https://plan.example.invalid"),
        ),
        (
            "cross site",
            403,
            save().add("Sec-Fetch-Site", "cross-site"),
        ),
        ("same site", 403, save().add("Sec-Fetch-Site", "same-site")),
        (
            "form",
            403,
            save().with("Content-Type", "application/x-www-form-urlencoded"),
        ),
        ("plain text", 403, save().with("Content-Type", "text/plain")),
        ("no content type", 403, save().without("Content-Type")),
        (
            "wrong host",
            403,
            save().with("Host", "keeper.example.invalid"),
        ),
        ("no host", 403, save().without("Host")),
        ("two hosts", 403, save().add("Host", "plan.example.invalid")),
        (
            "unknown path",
            404,
            Request::post("/next/api/settings", &json!({})),
        ),
        (
            "longer path",
            404,
            Request::post("/next/api/answer/", &json!({})),
        ),
        (
            "large body",
            413,
            Request::post("/next/api/answer", &json!({"text": huge})),
        ),
        ("large header", 431, save().add("X-Fill", &huge)),
    ];
    for (name, status, request) in refused {
        let got = send(&web.socket, &request);
        if status == 431 {
            assert!(got.is_none_or(|(code, _)| code == 431), "{name}");
        } else {
            let (code, body) = got.expect(name);
            assert_eq!(code, status, "{name}: {body}");
            assert_ne!(body["saved"], true, "{name}");
        }
    }
    for path in [
        "/next/api/answer",
        "/next/api/order",
        "/next/api/undo",
        "/next/api/later",
        "/next/api/more",
    ] {
        let mut get = save();
        get.method = "GET".into();
        get.path = path.into();
        assert_eq!(web.send(&get).0, 405, "{path}");
    }
    let mut put = save();
    put.method = "PUT".into();
    assert_eq!(web.send(&put).0, 405);
    let mut post = save();
    post.path = "/next/api/state".into();
    assert_eq!(web.send(&post).0, 405);

    // The answer does not tell which check failed.
    for request in [
        save().with("Remote-User", "guest"),
        save().without("Origin"),
    ] {
        assert_eq!(
            web.send(&request).1,
            json!({"saved": false, "reason": "not allowed"})
        );
    }
    // Another process than the proxy is closed before anything is read.
    let closed = web.instance("closed", "[\"demo\"]", |_| false);
    assert!(send(&closed, &save()).is_none());

    let bad = [
        json!({"request_id": "1", "key": "demo:ASK", "options": ["a"], "text": "", "replaces": 0,
            "shown": "0".repeat(64)}),
        json!({"request_id": uuid(2), "key": "demo:ASK", "options": ["a"], "text": "",
            "shown": "0".repeat(64)}),
        json!({"request_id": uuid(2), "key": "demo:ASK", "options": ["a"], "text": "",
            "replaces": 0, "shown": "0".repeat(64), "login": "owner"}),
    ];
    for body in bad {
        assert_eq!(
            web.send(&Request::post("/next/api/answer", &body)).0,
            400,
            "{body}"
        );
    }
    assert_eq!(web.keeper().posts, 0);

    let guest = web.send(&Request::get("/next/api/state").with("Remote-User", "guest"));
    assert_eq!(
        (guest.0, &guest.1["can_write"], &guest.1["login"]),
        (200, &json!(false), &json!("guest"))
    );
    assert_eq!(
        web.send(&Request::get("/next/api/state").without("Remote-User"))
            .0,
        401
    );

    // The same request without a fault is saved, so each refusal above had its own cause.
    let own = web.instance("own", "[\"demo\"]", own_uid);
    let (status, body) = send(&own, &save().add("Sec-Fetch-Site", "same-origin")).unwrap();
    assert_eq!((status, &body["saved"]), (200, &json!(true)), "{body}");
    assert_eq!(web.keeper().posts, 1);

    // With an answer and an order stored, the owner reads them and another login reads none.
    let order = json!({"request_id": uuid(3), "order": ["tools", "demo"], "replaces": 0});
    assert_eq!(web.send(&Request::post("/next/api/order", &order)).0, 200);
    let mine = web.state();
    assert_eq!(mine["answers"]["demo:ASK"]["login"], "owner", "{mine}");
    assert_eq!(mine["order"]["order"], order["order"], "{mine}");
    let guest = web.send(&Request::get("/next/api/state").with("Remote-User", "guest"));
    let nothing = json!({"can_write": false, "login_header": false, "login": "guest", "answers": {},
        "order": {"order": [], "login": null, "at": null, "seq": 0}, "can_undo": false});
    assert_eq!(guest, (200, nothing));
}

/// Start the built binary with `proxy_uid` in its configuration.
fn service(dir: &std::path::Path, proxy_uid: u32) -> Child {
    let file = dir.join("owner-web.toml");
    let socket = dir.join(format!("{proxy_uid}.sock"));
    let text = config_text(dir, "http://127.0.0.1:1", &socket, "[\"demo\"]");
    let text = text.replace("proxy_uid = 4000000", &format!("proxy_uid = {proxy_uid}"));
    std::fs::write(&file, text).unwrap();
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["owner", "serve", "--config"])
        .arg(&file)
        .env("HOME", dir)
        .env_remove("PLANGRAPH_ENV_FILE")
        .env_remove("XDG_STATE_HOME")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn a_service_with_no_pass_folder_named_delivers_from_the_one_below_its_state_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = service(dir.path(), 4_000_000);
    let record = dir
        .path()
        .join(".local/state/plangraph/pass/owner-web.sent.json");
    let made = wait_for(|| record.is_file());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(made, "no delivery without pass_dir");
}

/// Wait until `done` holds, for at most half a minute.
fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn starts_only_with_a_foreign_proxy_uid() {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: getuid cannot fail and has no preconditions.
    let own = unsafe { libc::getuid() };
    let mut refused = service(dir.path(), own);
    let ended = wait_for(|| refused.try_wait().unwrap().is_some());
    let _ = refused.kill();
    let output = refused.wait_with_output().unwrap();
    assert!(ended && !output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("proxy_uid"),
        "{output:?}"
    );
    assert!(!dir.path().join(format!("{own}.sock")).exists());

    let mut started = service(dir.path(), own + 1);
    let socket = dir.path().join(format!("{}.sock", own + 1));
    // This test is not the proxy, so its request is closed unread.
    let listening =
        wait_for(|| socket.exists() && std::os::unix::net::UnixStream::connect(&socket).is_ok());
    let closed = listening && send(&socket, &Request::get("/next/api/state")).is_none();
    let _ = started.kill();
    let _ = started.wait();
    assert!(closed);
}

/// The block that starts at `opening`, up to its closing brace.
fn block<'a>(text: &'a str, opening: &str) -> &'a str {
    let start = text.find(opening).expect(opening);
    let mut depth = 0;
    for (at, byte) in text[start..].bytes().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' if depth == 1 => return &text[start..=start + at],
            b'}' => depth -= 1,
            _ => {}
        }
    }
    panic!("unclosed block: {opening}");
}

#[test]
fn proxy_location_passes_only_what_the_service_checks() {
    let proxy = include_str!("../../../../deploy/keeper-proxy/nginx.conf");
    let example = include_str!("../../../../deploy/systemd/owner-web.toml.example");
    let tls = &proxy[proxy.find("listen 192.0.2.10:8788 ssl;").unwrap()..];
    let location = block(tls, "location ^~ /next/api/ {");
    assert_eq!(proxy.matches("location ^~ /next/api/").count(), 1);

    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&folder).unwrap();
    secret(&folder.join("owner-web.token"), "example");
    std::fs::write(folder.join("owner-web.toml"), example).unwrap();
    let config = Config::load(&folder.join("owner-web.toml"), home.path()).unwrap();
    let host = config.origin.strip_prefix("https://").unwrap();
    let socket = config.socket.file_name().unwrap().to_str().unwrap();

    for line in [
        format!("if ($http_host != \"{host}\") {{ return 404; }}"),
        "if ($request_method !~ ^(GET|POST)$) { return 405; }".into(),
        "client_max_body_size 8k;".into(),
        format!("proxy_pass http://unix:/run/owner-web/{socket}:/next/api/;"),
        "proxy_pass_request_headers off;".into(),
    ] {
        assert!(
            location.lines().any(|l| l.trim_start().starts_with(&line)),
            "{line}"
        );
    }
    let passed: Vec<&str> = location
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("proxy_set_header "))
        .collect();
    assert_eq!(
        passed,
        [
            "Host $http_host;",
            "Origin $http_origin;",
            "Sec-Fetch-Site $http_sec_fetch_site;",
            "Content-Type $content_type;",
            "Remote-User $http_remote_user;",
            "Plangraph-Login $http_plangraph_login;",
        ]
    );
    assert!(!location.contains("proxy_pass_header") && !location.contains("include "));
    let compose = include_str!("../../../../deploy/keeper-proxy/docker-compose.yml");
    assert!(compose.contains(":/run/owner-web:ro\n"));
}

#[test]
fn a_token_file_open_to_others_stops_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("owner-web.toml");
    let socket = dir.path().join("owner.sock");
    let text = config_text(dir.path(), "http://127.0.0.1:1", &socket, "[\"demo\"]");
    std::fs::write(&file, text).unwrap();
    let token = dir.path().join("token");
    assert!(Config::load(&file, dir.path()).is_ok());
    for open in [
        std::fs::Permissions::from_mode(0o640),
        std::fs::Permissions::from_mode(0o620),
        std::fs::Permissions::from_mode(0o604),
        std::fs::Permissions::from_mode(0o602),
    ] {
        let mode = open.mode();
        std::fs::set_permissions(&token, open).unwrap();
        let refusal = Config::load(&file, dir.path())
            .err()
            .unwrap_or_else(|| panic!("mode {mode:o} was accepted"));
        assert!(refusal.contains(token.to_str().unwrap()), "{refusal}");
        assert!(!refusal.contains("stub-token"), "{refusal}");
    }
}
