//! Who reaches the service at all, and who may write through it.
use super::support::{answer, config_text, own_uid, send, uuid, Request, Web};
use serde_json::json;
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
    for path in ["/next/api/answer", "/next/api/order", "/next/api/undo"] {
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
        json!({"request_id": "1", "key": "demo:ASK", "options": ["a"], "text": "", "replaces": 0}),
        json!({"request_id": uuid(2), "key": "demo:ASK", "options": ["a"], "text": ""}),
        json!({"request_id": uuid(2), "key": "demo:ASK", "options": ["a"], "text": "",
            "replaces": 0, "login": "owner"}),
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
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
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
