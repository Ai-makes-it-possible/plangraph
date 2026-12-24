//! Who is signed in: the profile per login, a reader's projects, and everyone else.
use super::support::{answer, config_text, own_uid, send, uuid, Request, Web, OWNER};
use plangraph_cli::owner_web::{bind, serve, Config};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SIGN_OUT: &str = "https://auth.example.invalid/logout";

/// One more service on the same keeper, with a sign-out address and these readers.
fn service(web: &Web, name: &str, top: &str, readers: &str) -> Result<PathBuf, String> {
    let dir = web.dir.path();
    let socket = dir.join(format!("{name}.sock"));
    let file = dir.join(format!("{name}.toml"));
    let text = config_text(dir, web.url(), &socket, "[\"demo\", \"tools\"]");
    let text = format!("sign_out_url = \"{SIGN_OUT}\"\n{top}{text}[readers]\n{readers}");
    std::fs::write(&file, text).unwrap();
    let config = Config::load(&file, dir)?;
    let listener = bind(&config).unwrap();
    std::thread::spawn(move || serve(listener, config, own_uid).unwrap());
    Ok(socket)
}

fn readers(web: &Web) -> PathBuf {
    let readers = "guest = [\"demo\", \"lab\"]\nother = [\"tools\"]\n";
    service(web, "readers", "", readers).unwrap()
}

fn call(socket: &Path, request: &Request) -> (u16, Value) {
    send(socket, request).expect("the service answered")
}

fn state(socket: &Path, login: &str) -> Value {
    let request = Request::get("/next/api/state").with("Remote-User", login);
    let (status, state) = call(socket, &request);
    assert_eq!(status, 200, "{state}");
    state
}

fn profile(id: u64, login: &str, name: &str, order: &[&str], replaces: i64) -> Request {
    let body = json!({"request_id": uuid(id), "name": name, "colours": "dark", "order": order,
        "replaces": replaces});
    let request = Request::post("/next/api/profile", &body);
    request.with("Remote-User", login)
}

fn nothing(login: &str) -> Value {
    json!({"can_write": false, "login": login, "answers": {},
        "order": {"order": [], "login": null, "at": null, "seq": 0}, "can_undo": false,
        "sign_out": SIGN_OUT})
}

#[test]
fn a_reader_gets_the_projects_given_and_nothing_of_the_owner() {
    let web = Web::new();
    let socket = readers(&web);
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "private words", 0).0, 200);
    let order = json!({"request_id": uuid(2), "order": ["tools", "demo"], "replaces": 0});
    assert_eq!(web.send(&Request::post("/next/api/order", &order)).0, 200);
    let mut expected = nothing("guest");
    expected["order"]["order"] = json!(["demo", "lab"]);
    expected["reader"] = json!({"projects": ["demo", "lab"]});
    let seen = state(&socket, "guest");
    assert_eq!(seen, expected);
    for hidden in ["private", OWNER, "tools", "ASK"] {
        assert!(!seen.to_string().contains(hidden), "{hidden}: {seen}");
    }
    assert_eq!(
        state(&socket, "other")["reader"]["projects"],
        json!(["tools"])
    );
    // The owner has what the owner had, and where to sign out.
    let mine = state(&socket, OWNER);
    assert_eq!(mine["sign_out"], SIGN_OUT);
    assert_eq!(mine["answers"]["demo:ASK"]["text"], "private words");
    assert!(
        mine.get("reader").is_none() && mine.get("profile").is_none(),
        "{mine}"
    );
}

#[test]
fn a_profile_is_stored_by_login_name() {
    let web = Web::new();
    let socket = readers(&web);
    let (status, saved) = call(&socket, &profile(1, "guest", "Gee", &["lab", "demo"], 0));
    assert_eq!((status, &saved["saved"]), (200, &json!(true)), "{saved}");
    assert_eq!(
        (&saved["login"], &saved["to"]),
        (&json!("guest"), &Value::Null)
    );
    let row = web.keeper().rows[0].clone();
    assert_eq!(
        (
            &row["trace_id"],
            &row["key"],
            &row["to"],
            &row["body"]["login"]
        ),
        (
            &json!("owner-profile"),
            &json!("guest"),
            &json!("owner-log"),
            &json!("guest")
        )
    );
    let seen = state(&socket, "guest");
    let held = json!({"name": "Gee", "colours": "dark", "order": ["lab", "demo"], "seq": 1});
    assert_eq!(seen["profile"], held, "{seen}");
    assert_eq!(seen["order"]["order"], json!(["lab", "demo"]), "{seen}");
    // A page takes an order only with a number.
    assert_eq!(seen["order"]["seq"], 1, "{seen}");
    // The identical request finds the row; a stale one is told the value in effect.
    assert_eq!(
        call(&socket, &profile(1, "guest", "Gee", &["lab", "demo"], 0)).1["seq"],
        1
    );
    let (status, stale) = call(&socket, &profile(2, "guest", "Gigi", &[], 0));
    assert_eq!(
        (status, &stale["value"]["name"]),
        (409, &json!("Gee")),
        "{stale}"
    );
    // The owner's is another chain, and neither sees the other's.
    let (status, own) = call(&socket, &profile(1, OWNER, "Boss", &[], 0));
    assert_eq!(status, 200, "{own}");
    assert_eq!(state(&socket, OWNER)["profile"]["name"], "Boss");
    assert_eq!(state(&socket, "guest")["profile"]["name"], "Gee");
    assert!(state(&socket, "other").get("profile").is_none());
    assert_eq!(web.keeper().rows.len(), 2);
    // A project taken back leaves the order that was saved with it.
    let fewer = service(&web, "fewer", "", "guest = [\"demo\"]\n").unwrap();
    let seen = state(&fewer, "guest");
    assert_eq!(seen["profile"]["order"], json!(["demo"]), "{seen}");
    assert_eq!(seen["order"]["order"], json!(["demo"]), "{seen}");
}

#[test]
fn what_a_profile_may_hold() {
    let web = Web::new();
    let socket = readers(&web);
    let long = "n".repeat(65);
    let mut colours = profile(5, "guest", "Gee", &[], 0);
    colours = colours.field("colours", json!("blue"));
    for (case, request) in [
        (
            "a project not given",
            profile(1, "guest", "Gee", &["tools"], 0),
        ),
        (
            "a project twice",
            profile(2, "guest", "Gee", &["demo", "demo"], 0),
        ),
        ("a long name", profile(3, "guest", &long, &[], 0)),
        ("a line break", profile(4, "guest", "G\nee", &[], 0)),
        ("another colour", colours),
        (
            "an order of the owner",
            profile(6, OWNER, "Boss", &["demo"], 0),
        ),
    ] {
        let (status, body) = call(&socket, &request);
        assert_eq!(status, 422, "{case}: {body}");
    }
    assert_eq!(web.keeper().posts, 0);
    assert_eq!(call(&socket, &profile(7, "guest", "", &[], 0)).0, 200);
}

#[test]
fn a_reader_writes_only_a_profile_and_others_get_nothing() {
    let web = Web::new();
    let probe = "test_login = \"probe\"\ntest_key = \"demo:ASK\"\n";
    let socket = service(&web, "all", probe, "guest = [\"demo\"]\n").unwrap();
    let post = |path: &str, login: &str, body: Value| {
        Request::post(path, &body).with("Remote-User", login)
    };
    let order = json!({"request_id": uuid(1), "order": ["demo"], "replaces": 0});
    let undo = json!({"request_id": uuid(2), "replaces": 0});
    let good = profile(3, "guest", "Gee", &[], 0);
    let history = Request::get("/next/api/history").with("Remote-User", "guest");
    let refused: Vec<(&str, u16, Request)> = vec![
        (
            "a reader's answer",
            403,
            answer(4, "demo:ASK", &["a"], "", 0).with("Remote-User", "guest"),
        ),
        (
            "a reader's order",
            403,
            post("/next/api/order", "guest", order),
        ),
        (
            "a reader's undo",
            403,
            post("/next/api/undo", "guest", undo),
        ),
        ("a reader's history", 403, history),
        (
            "a stranger's profile",
            403,
            profile(5, "stranger", "S", &[], 0),
        ),
        (
            "the test login's profile",
            403,
            profile(6, "probe", "P", &[], 0),
        ),
        ("no login", 401, good.clone().without("Remote-User")),
        (
            "the header twice",
            401,
            good.clone().add("Remote-User", OWNER),
        ),
        (
            "joined",
            403,
            good.clone().with("Remote-User", "guest, owner"),
        ),
        (
            "another case",
            403,
            good.clone().with("Remote-User", "Guest"),
        ),
        (
            "a foreign origin",
            403,
            good.clone().with("Origin", "https://x.invalid"),
        ),
        (
            "a form",
            403,
            good.clone().with("Content-Type", "text/plain"),
        ),
    ];
    for (case, expected, request) in refused {
        let (status, body) = call(&socket, &request);
        assert_eq!(status, expected, "{case}: {body}");
    }
    assert_eq!(web.keeper().posts, 0);
    assert_eq!(state(&socket, "stranger"), nothing("stranger"));
    assert_eq!(state(&socket, "Guest"), nothing("Guest"));
}

#[test]
fn a_wrong_reader_or_sign_out_address_stops_the_start() {
    let web = Web::new();
    let probe = "test_login = \"probe\"\ntest_key = \"demo:ASK\"\n";
    assert!(service(&web, "good", probe, "\"a.b@c-d_e\" = [\"demo\"]\n").is_ok());
    for (case, readers) in [
        ("the owner", "owner = [\"demo\"]\n"),
        ("the owner in capitals", "Owner = [\"demo\"]\n"),
        ("the test login", "Probe = [\"demo\"]\n"),
        ("a path", "\"../x\" = [\"demo\"]\n"),
        ("a hidden name", "\".x\" = [\"demo\"]\n"),
        ("two names", "\"a b\" = [\"demo\"]\n"),
        ("no project", "guest = []\n"),
        ("no project key", "guest = [\"../x\"]\n"),
    ] {
        let refused = service(&web, "bad", probe, readers).expect_err(case);
        assert!(refused.contains("readers"), "{case}: {refused}");
    }
    for address in ["javascript:alert(1)", "https://a b", ""] {
        let top = format!("sign_out_url = \"{address}\"\n");
        let dir = web.dir.path();
        let file = dir.join("sign-out.toml");
        let text = config_text(dir, web.url(), &dir.join("s.sock"), "[\"demo\"]");
        std::fs::write(&file, format!("{top}{text}")).unwrap();
        let refused = Config::load(&file, dir).err().expect(address);
        assert!(refused.contains("sign_out_url"), "{address}: {refused}");
    }
}
