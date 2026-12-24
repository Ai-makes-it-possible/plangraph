//! The test login: it proves the way of a save and can never speak for the owner.
use super::stub::two_choices;
use super::support::{answer, config_text, own_uid, send, uuid, Request, Web, HOST, ORIGIN, OWNER};
use plangraph_cli::owner_web::{bind, serve, Config};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Command, Output};

const PROBE: &str = "probe";
const SET: &str = "test_login = \"probe\"\ntest_key = \"demo:TRY\"\n";

/// A stub keeper with the test item beside the owner's question.
fn web() -> Web {
    let web = Web::new();
    web.keeper().item("demo:TRY", "question", two_choices());
    web
}

/// One more service on the same keeper with these lines in its configuration.
fn service(web: &Web, extra: &str) -> Result<PathBuf, String> {
    service_at(web, extra, "probe")
}

fn service_at(web: &Web, extra: &str, name: &str) -> Result<PathBuf, String> {
    let dir = web.dir.path();
    let socket = dir.join(format!("{name}.sock"));
    let file = dir.join(format!("{name}.toml"));
    let text = config_text(dir, web.url(), &socket, "[\"demo\", \"tools\"]");
    std::fs::write(&file, format!("{extra}{text}")).unwrap();
    let config = Config::load(&file, dir)?;
    let listener = bind(&config).unwrap();
    std::thread::spawn(move || serve(listener, config, own_uid).unwrap());
    Ok(socket)
}

fn as_probe(request: Request) -> Request {
    request.with("Remote-User", PROBE)
}

fn save(id: u64, key: &str, option: &str, replaces: i64) -> Request {
    as_probe(answer(id, key, &[option], "", replaces))
}

fn call(socket: &std::path::Path, request: &Request) -> (u16, Value) {
    send(socket, request).expect("the service answered")
}

fn command(web: &Web, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("owner")
        .args(args)
        .env("HOME", web.dir.path())
        .env("PG_URL", web.url())
        .env("PG_TOKEN_FILE", web.dir.path().join("token"))
        .env_remove("PLANGRAPH_ENV_FILE")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .output()
        .unwrap()
}

fn printed(output: &Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn without_the_two_settings_the_login_is_any_other() {
    let web = web();
    let (status, body) = web.send(&save(1, "demo:TRY", "a", 0));
    assert_eq!(status, 403, "{body}");
    let (_, state) = web.send(&as_probe(Request::get("/next/api/state")));
    assert_eq!(
        state,
        json!({"can_write": false, "login": PROBE, "answers": {},
            "order": {"order": [], "login": null, "at": null, "seq": 0}, "can_undo": false})
    );
    assert_eq!(web.keeper().posts, 0);
}

#[test]
fn it_saves_for_its_one_item_and_the_row_is_no_answer_of_the_owner() {
    let web = web();
    let socket = service(&web, SET).unwrap();
    let (status, saved) = call(&socket, &save(1, "demo:TRY", "a", 0));
    assert_eq!((status, &saved["saved"]), (200, &json!(true)), "{saved}");
    assert_eq!(
        (&saved["login"], &saved["to"]),
        (&json!(PROBE), &Value::Null)
    );
    let row = web.keeper().rows[0].clone();
    assert_eq!(
        (&row["trace_id"], &row["to"], &row["key"]),
        (
            &json!("owner-test"),
            &json!("owner-log"),
            &json!("demo:TRY")
        )
    );
    assert_eq!(row["body"]["login"], PROBE);
    assert_eq!(row["body"]["kind"], "test");
    assert!(row["body"].get("text").is_none(), "{row}");
    // The identical request finds the row; a change replaces it.
    assert_eq!(call(&socket, &save(1, "demo:TRY", "a", 0)).1["seq"], 1);
    let (status, changed) = call(&socket, &save(2, "demo:TRY", "b", 1));
    assert_eq!((status, &changed["seq"]), (200, &json!(2)), "{changed}");
    assert_eq!(web.keeper().rows.len(), 2);
    let (status, stale) = call(&socket, &save(3, "demo:TRY", "a", 1));
    assert_eq!((status, &stale["seq"]), (409, &json!(2)), "{stale}");

    // The owner's page, and the commands an agent answers to, hold nothing of it.
    let mine = web.state();
    assert_eq!(mine["answers"], json!({}), "{mine}");
    let listed = printed(&command(&web, &["answers", "--json"]));
    assert_eq!(listed, json!({"answers": []}));
    let tested = printed(&command(&web, &["answers", "--test", "--json"]));
    assert_eq!(
        tested["answers"].as_array().map(Vec::len),
        Some(1),
        "{tested}"
    );
    assert_eq!(tested["answers"][0]["login"], PROBE);
    assert_eq!(tested["answers"][0]["options"], json!(["b"]));
    let text = command(&web, &["answers", "--test"]);
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.starts_with("#2 demo:TRY by probe"), "{text}");
    assert!(text.contains("a test, not an answer"), "{text}");
    let taken = command(&web, &["answers", "--take", "2"]);
    assert_eq!(taken.status.code(), Some(2), "{taken:?}");
    assert!(web.keeper().acks.is_empty());
    let both = command(&web, &["answers", "--test", "--take", "2"]);
    assert_eq!(both.status.code(), Some(2), "{both:?}");
}

#[test]
fn every_other_write_and_every_forged_login_is_refused() {
    let web = web();
    web.keeper()
        .aliases
        .insert("demo:OLD-TRY".into(), "demo:TRY".into());
    let socket = service(&web, SET).unwrap();
    let shown = plangraph_cli::owner_web::question_digest(&json!({"choices": two_choices()}));
    let post = |path: &str, body: Value| as_probe(Request::post(path, &body));
    let order = json!({"request_id": uuid(1), "order": ["tools"], "replaces": 0});
    let undo = json!({"request_id": uuid(2), "replaces": 0});
    let later =
        json!({"request_id": uuid(3), "key": "demo:TRY", "day": "2031-01-01", "replaces": 0});
    let more = json!({"request_id": uuid(4), "key": "demo:TRY", "text": "why", "replaces": 0,
        "shown": shown});
    let good = save(5, "demo:TRY", "a", 0);
    let refused: Vec<(&str, u16, Request)> = vec![
        ("another item", 422, save(6, "demo:ASK", "a", 0)),
        (
            "an old name of the item",
            422,
            save(7, "demo:OLD-TRY", "a", 0),
        ),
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
            as_probe(Request::get("/next/api/history")),
        ),
        ("no login", 401, good.clone().without("Remote-User")),
        (
            "the header twice",
            401,
            good.clone().add("Remote-User", PROBE),
        ),
        (
            "twice with the owner",
            401,
            good.clone().add("Remote-User", OWNER),
        ),
        (
            "joined",
            403,
            good.clone().with("Remote-User", "probe, owner"),
        ),
        (
            "another case",
            403,
            good.clone().with("Remote-User", "Probe"),
        ),
        (
            "a foreign origin",
            403,
            good.clone().with("Origin", "https://x.invalid"),
        ),
        (
            "a foreign host",
            403,
            good.clone().with("Host", "x.invalid"),
        ),
    ];
    for (name, expected, request) in refused {
        let (status, body) = call(&socket, &request);
        assert_eq!(status, expected, "{name}: {body}");
    }
    assert_eq!(web.keeper().posts, 0);
    assert_eq!(
        (HOST, ORIGIN.ends_with(HOST)),
        ("plan.example.invalid", true)
    );
    // A test item that has moved elsewhere is another item.
    web.keeper().rename("demo:TRY", "demo:ASK2");
    let (status, moved) = call(&socket, &save(8, "demo:TRY", "a", 0));
    assert_eq!(status, 422, "{moved}");
    assert_eq!(web.keeper().posts, 0);
}

#[test]
fn it_sees_nothing_of_the_owner() {
    let web = web();
    let socket = service(&web, SET).unwrap();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "private words", 0).0, 200);
    let order = json!({"request_id": uuid(2), "order": ["tools", "demo"], "replaces": 0});
    assert_eq!(web.send(&Request::post("/next/api/order", &order)).0, 200);
    // Also an answer of the owner to the test item itself stays the owner's.
    assert_eq!(web.answer(3, "demo:TRY", &["b"], "my own try", 0).0, 200);
    let (status, state) = call(&socket, &as_probe(Request::get("/next/api/state")));
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        state,
        json!({"can_write": true, "login": PROBE, "answers": {}, "test_key": "demo:TRY",
            "order": {"order": [], "login": null, "at": null, "seq": 0}, "can_undo": false})
    );
    // Its first answer replaces nothing of the owner's.
    let (status, saved) = call(&socket, &save(4, "demo:TRY", "a", 0));
    assert_eq!(status, 200, "{saved}");
    let (_, state) = call(&socket, &as_probe(Request::get("/next/api/state")));
    assert_eq!(state["answers"]["demo:TRY"]["login"], PROBE, "{state}");
    assert!(!state.to_string().contains(OWNER), "{state}");
    assert_eq!(web.state()["answers"]["demo:TRY"]["text"], "my own try");
}

#[test]
fn the_same_request_id_as_the_owners_stands_apart() {
    let web = web();
    let socket = service(&web, SET).unwrap();
    assert_eq!(web.answer(1, "demo:TRY", &["b"], "", 0).0, 200);
    let (status, saved) = call(&socket, &save(1, "demo:TRY", "a", 0));
    assert_eq!((status, &saved["login"]), (200, &json!(PROBE)), "{saved}");
    assert_eq!(web.keeper().rows.len(), 2);
}

#[test]
fn another_test_login_sees_nothing_of_the_one_before_it() {
    let web = web();
    let socket = service(&web, SET).unwrap();
    assert_eq!(call(&socket, &save(1, "demo:TRY", "a", 0)).0, 200);
    let set = "test_login = \"trial\"\ntest_key = \"demo:TRY\"\n";
    let next = service_at(&web, set, "trial").unwrap();
    let as_trial = |request: Request| request.with("Remote-User", "trial");

    let (status, state) = call(&next, &as_trial(Request::get("/next/api/state")));
    assert_eq!((status, &state["answers"]), (200, &json!({})), "{state}");
    // Neither a save that names the other's row nor its repeated request shows that row.
    for request in [save(2, "demo:TRY", "b", 1), save(1, "demo:TRY", "a", 0)] {
        let (status, body) = call(&next, &as_trial(request));
        assert_eq!(status, 409, "{body}");
        assert!(!body.to_string().contains(PROBE), "{body}");
        assert!(body["at"].is_null(), "{body}");
    }
    assert_eq!(web.keeper().rows.len(), 1);

    let (status, saved) = call(&next, &as_trial(save(3, "demo:TRY", "b", 0)));
    assert_eq!((status, &saved["login"]), (200, &json!("trial")), "{saved}");
    let (_, state) = call(&next, &as_trial(Request::get("/next/api/state")));
    assert_eq!(state["answers"]["demo:TRY"]["login"], "trial", "{state}");
    let tested = printed(&command(&web, &["answers", "--test", "--json"]));
    let logins: Vec<&Value> = tested["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["login"])
        .collect();
    assert_eq!(logins, [PROBE, "trial"], "{tested}");
}

#[test]
fn a_repeated_request_for_a_test_item_that_has_moved_is_refused() {
    let web = web();
    let socket = service(&web, SET).unwrap();
    assert_eq!(call(&socket, &save(1, "demo:TRY", "a", 0)).0, 200);
    web.keeper().rename("demo:TRY", "demo:ASK2");
    let (status, body) = call(&socket, &save(1, "demo:TRY", "a", 0));
    assert_eq!(status, 422, "{body}");
    assert_eq!(web.keeper().rows.len(), 1);
}

#[test]
fn a_wrong_setting_stops_the_start() {
    let web = web();
    assert!(service(&web, SET).is_ok());
    for (case, extra) in [
        (
            "the owner's name",
            "test_login = \"owner\"\ntest_key = \"demo:TRY\"\n",
        ),
        (
            "the owner's name in capitals",
            "test_login = \"OWNER\"\ntest_key = \"demo:TRY\"\n",
        ),
        ("no item", "test_login = \"probe\"\n"),
        ("no login", "test_key = \"demo:TRY\"\n"),
        (
            "an empty login",
            "test_login = \"\"\ntest_key = \"demo:TRY\"\n",
        ),
        (
            "two names",
            "test_login = \"a b\"\ntest_key = \"demo:TRY\"\n",
        ),
        (
            "no item key",
            "test_login = \"probe\"\ntest_key = \"a b\"\n",
        ),
    ] {
        let refused = service(&web, extra).expect_err(case);
        assert!(refused.contains("test_"), "{case}: {refused}");
    }
}
