//! Write admission and state discovery through the socket used by the sidecar.
use super::profiles::service;
use super::support::{answer, call, uuid, Request, Web, OWNER};
use serde_json::{json, Value};

const HEADER: &str = "Plangraph-Login";
const PROBE: &str = "test_login = \"probe\"\ntest_key = \"demo:ASK\"\n";
const KEY: &str = "demo:ASK";

/// An absent header has different meaning from a present header with an unusable value.
fn headers(request: &Request, login: &str) -> [(&'static str, Request); 6] {
    [
        ("missing", request.clone().without(HEADER)),
        ("right", request.clone().with(HEADER, login)),
        (
            "forged",
            request
                .clone()
                .with(HEADER, if login == OWNER { "guest" } else { OWNER }),
        ),
        ("empty", request.clone().with(HEADER, "")),
        (
            "repeated",
            request.clone().with(HEADER, login).add(HEADER, login),
        ),
        ("unreadable", request.clone().with(HEADER, "é")),
    ]
}

/// Check every write for each role and header form before application validation.
#[test]
fn write_admission_distinguishes_missing_and_bad_login_headers() {
    let web = Web::new();
    let socket = service(&web, "admission", PROBE, "guest = [\"demo\"]\n").unwrap();
    let mut differences = Vec::new();
    for login in [OWNER, "probe", "guest", "stranger"] {
        for path in ["answer", "order", "undo", "later", "more", "profile"] {
            let request =
                Request::post(&format!("/next/api/{path}"), &json!({})).with("Remote-User", login);
            let profile = path == "profile";
            for (form, request) in headers(&request, login) {
                let allowed = match form {
                    "missing" => login == OWNER && !profile,
                    "right" => {
                        login == OWNER
                            || (login == "guest" && profile)
                            || (login == "probe" && path == "answer")
                    }
                    _ => false,
                };
                let setup = form == "missing" && profile && matches!(login, OWNER | "guest");
                let expected = if allowed {
                    (400, "the request is not in the expected form")
                } else if setup {
                    (403, "profile not set up yet")
                } else {
                    (403, "not allowed")
                };
                let (status, body) = call(&socket, &request);
                if (status, body["reason"].as_str()) != (expected.0, Some(expected.1)) {
                    differences.push(format!(
                        "{login} {path} {form}: expected {expected:?}, got {status} {body}"
                    ));
                }
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    assert_eq!(web.keeper().posts, 0);
}

/// The state reports presence for every role and ignores the value of the header.
#[test]
fn state_reports_login_header_presence_without_using_its_value() {
    let web = Web::new();
    let socket = service(&web, "state-header", PROBE, "guest = [\"demo\"]\n").unwrap();
    for login in [OWNER, "probe", "guest", "stranger"] {
        let request = Request::get("/next/api/state").with("Remote-User", login);
        let (status, mut expected) = call(&socket, &request);
        assert_eq!(status, 200);
        for (form, request) in headers(&request, login) {
            expected["login_header"] = json!(form != "missing");
            assert_eq!(
                call(&socket, &request),
                (200, expected.clone()),
                "{login} {form}"
            );
        }
        assert_eq!(
            call(&socket, &request.without("Remote-User").with(HEADER, login)).0,
            401
        );
    }
}

/// Send a valid write without the header and require the keeper's saved reply.
fn save(web: &Web, request: Request) -> Value {
    let request = request.without(HEADER);
    let (status, reply) = web.send(&request);
    assert_eq!(
        (status, &reply["saved"], &reply["login"]),
        (200, &json!(true), &json!(OWNER)),
        "{}: {reply}",
        request.path
    );
    reply
}

/// All five writes from main still save through the existing proxy.
#[test]
fn the_owner_can_save_all_existing_writes_without_the_login_header() {
    let web = Web::new();
    let post = |path, body| Request::post(path, &body);
    let item = web.keeper().find(KEY).unwrap().clone();
    let shown = plangraph_cli::owner_web::question_digest(&item);
    let answer = answer(1, KEY, &["a"], "My answer", 0).showing(&item);
    save(&web, answer);
    let order = save(
        &web,
        post(
            "/next/api/order",
            json!({
                "request_id": uuid(2), "order": ["tools", "demo"], "replaces": 0
            }),
        ),
    );
    save(
        &web,
        post(
            "/next/api/undo",
            json!({
                "request_id": uuid(3), "replaces": order["seq"]
            }),
        ),
    );
    save(
        &web,
        post(
            "/next/api/later",
            json!({
                "request_id": uuid(4), "key": KEY, "day": "2030-01-05", "replaces": 0
            }),
        ),
    );
    save(
        &web,
        post(
            "/next/api/more",
            json!({
                "request_id": uuid(5), "key": KEY, "text": "Which colour?", "shown": shown, "replaces": 0
            }),
        ),
    );
    let state = web.state();
    assert_eq!(state["answers"][KEY]["text"], "My answer");
    assert_eq!(state["order"]["order"], json!(["demo", "tools"]));
    assert_eq!(state["later"][KEY]["day"], "2030-01-05");
    assert_eq!(state["asked"][KEY]["text"], "Which colour?");
}
