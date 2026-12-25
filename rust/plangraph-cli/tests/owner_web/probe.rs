//! Refusals at the owner web service for unlisted or malformed logins.
use super::support::{answer, uuid, Request, Web, HOST, ORIGIN, OWNER};
use serde_json::{json, Value};

const STRANGER: &str = "stranger";

#[test]
fn without_the_two_settings_the_login_is_any_other() {
    let web = Web::new();
    let request = answer(1, "demo:ASK", &["a"], "", 0).with("Remote-User", STRANGER);
    let (status, body) = web.send(&request);
    assert_eq!(status, 403, "{body}");
    let (_, state) = web.send(&Request::get("/next/api/state").with("Remote-User", STRANGER));
    assert_eq!(
        state,
        json!({"can_write": false, "login_header": false, "login": STRANGER, "answers": {},
            "order": {"order": [], "login": null, "at": null, "seq": 0}, "can_undo": false})
    );
    assert_eq!(web.keeper().posts, 0);
}

#[test]
fn every_other_write_and_every_forged_login_is_refused() {
    let web = Web::new();
    let shown = plangraph_cli::owner_web::question_digest(web.keeper().find("demo:ASK").unwrap());
    let post = |path: &str, body: Value| Request::post(path, &body).with("Remote-User", STRANGER);
    let order = json!({"request_id": uuid(1), "order": ["tools"], "replaces": 0});
    let undo = json!({"request_id": uuid(2), "replaces": 0});
    let later =
        json!({"request_id": uuid(3), "key": "demo:ASK", "day": "2031-01-01", "replaces": 0});
    let more = json!({"request_id": uuid(4), "key": "demo:ASK", "text": "why", "replaces": 0,
        "shown": shown});
    let owner_answer = answer(5, "demo:ASK", &["a"], "", 0);
    let good = owner_answer.clone().with("Remote-User", STRANGER);
    let refused: Vec<(&str, u16, Request)> = vec![
        ("an order", 403, post("/next/api/order", order)),
        ("an undo", 403, post("/next/api/undo", undo)),
        ("a reminder", 403, post("/next/api/later", later)),
        (
            "a request for information",
            403,
            post("/next/api/more", more),
        ),
        (
            "the history",
            403,
            Request::get("/next/api/history").with("Remote-User", STRANGER),
        ),
        ("no login", 401, good.clone().without("Remote-User")),
        (
            "the header twice",
            401,
            good.clone().add("Remote-User", STRANGER),
        ),
        (
            "twice with the owner",
            401,
            good.clone().add("Remote-User", OWNER),
        ),
        (
            "joined",
            403,
            good.clone().with("Remote-User", "stranger, owner"),
        ),
        (
            "another case",
            403,
            good.clone().with("Remote-User", "Owner"),
        ),
        (
            "a foreign origin",
            403,
            owner_answer.clone().with("Origin", "https://x.invalid"),
        ),
        (
            "a foreign host",
            403,
            owner_answer.clone().with("Host", "x.invalid"),
        ),
    ];
    for (name, expected, request) in refused {
        let (status, body) = web.send(&request);
        assert_eq!(status, expected, "{name}: {body}");
    }
    assert_eq!(web.keeper().posts, 0);
    assert_eq!(
        (HOST, ORIGIN.ends_with(HOST)),
        ("plan.example.invalid", true)
    );
}
