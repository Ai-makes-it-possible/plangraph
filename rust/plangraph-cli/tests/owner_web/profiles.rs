//! Who is signed in: the profile per login, a reader's projects, and everyone else.
use super::support::{answer, config_text, own_uid, send, uuid, Request, Web, OWNER};
use plangraph_cli::owner_web::{bind, serve, Config};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SIGN_OUT: &str = "https://auth.example.invalid/logout";

/// One more service on the same keeper, with a sign-out address and these readers.
pub(super) fn service(web: &Web, name: &str, top: &str, readers: &str) -> Result<PathBuf, String> {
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

/// Read the signed-in state from the socket.
pub(super) fn state(socket: &Path, login: &str) -> Value {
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

#[test]
fn a_write_names_the_login_it_was_made_for() {
    let web = Web::new();
    let socket = readers(&web);
    let made_for_guest = |request: Request, proxy: &str| {
        request
            .with("Remote-User", proxy)
            .with("Plangraph-Login", "guest")
    };
    let good = profile(1, "guest", "Gee", &[], 0);
    let order = json!({"request_id": uuid(2), "order": ["demo"], "replaces": 0});
    let order = Request::post("/next/api/order", &order);
    for (case, request) in [
        // The proxy's session changed between the edit and the save.
        ("another reader", made_for_guest(good.clone(), "other")),
        ("the owner", made_for_guest(good.clone(), OWNER)),
        ("the owner's order", made_for_guest(order.clone(), OWNER)),
        (
            "an answer",
            made_for_guest(answer(3, "demo:ASK", &["a"], "", 0), OWNER),
        ),
        ("no name", good.clone().without("Plangraph-Login")),
        ("two names", good.clone().add("Plangraph-Login", "guest")),
        (
            "another case",
            good.clone().with("Plangraph-Login", "Guest"),
        ),
        ("an order without a name", order.without("Plangraph-Login")),
    ] {
        let (status, body) = call(&socket, &request);
        assert_eq!(status, 403, "{case}: {body}");
    }
    assert_eq!(web.keeper().posts, 0);
    assert_eq!(call(&socket, &good).0, 200);
}

#[test]
fn a_conflict_leaves_out_a_project_that_is_not_given_any_more() {
    let web = Web::new();
    let socket = readers(&web);
    let saved = profile(1, "guest", "Gee", &["lab", "demo"], 0);
    assert_eq!(call(&socket, &saved).0, 200);
    let fewer = service(&web, "fewer", "", "guest = [\"demo\"]\n").unwrap();
    let stale = profile(2, "guest", "Gigi", &["demo"], 0);
    let (status, body) = call(&fewer, &stale);
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["value"]["order"], json!(["demo"]), "{body}");
    assert!(!body.to_string().contains("lab"), "{body}");
}

#[test]
fn a_profile_takes_no_other_field() {
    let web = Web::new();
    let socket = readers(&web);
    for (name, value) in [("note", json!("free text")), ("login", json!("other"))] {
        let request = profile(1, "guest", "Gee", &[], 0).field(name, value);
        let (status, body) = call(&socket, &request);
        assert_eq!(status, 400, "{name}: {body}");
    }
    assert_eq!(web.keeper().posts, 0);
}

#[test]
fn a_sign_out_address_that_no_browser_opens_stops_the_start() {
    let web = Web::new();
    let dir = web.dir.path();
    let file = dir.join("sign-out.toml");
    for address in [
        "https://[",
        "https://[::1",
        "https://auth.example.invalid:99999/out",
        "https://:443/out",
    ] {
        let text = config_text(dir, web.url(), &dir.join("s.sock"), "[\"demo\"]");
        std::fs::write(&file, format!("sign_out_url = \"{address}\"\n{text}")).unwrap();
        let refused = Config::load(&file, dir).err().expect(address);
        assert!(refused.contains("sign_out_url"), "{address}: {refused}");
    }
}

#[test]
fn a_profile_that_cannot_be_read_leaves_the_state() {
    let web = Web::new();
    let socket = readers(&web);
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "kept", 0).0, 200);
    web.keeper().profile_broken = true;
    let mine = state(&socket, OWNER);
    assert_eq!(mine["answers"]["demo:ASK"]["text"], "kept", "{mine}");
    assert!(mine.get("profile").is_none(), "{mine}");
    let theirs = state(&socket, "guest");
    assert_eq!(theirs["order"]["order"], json!(["demo", "lab"]), "{theirs}");
    assert_eq!(theirs["order"]["seq"], 0, "{theirs}");
}

#[test]
fn a_slow_reading_of_the_profile_comes_before_the_look_up_of_a_take() {
    let web = Web::new();
    assert_eq!(web.answer(1, "demo:ASK", &["a"], "", 0).0, 200);
    let socket = readers(&web);
    assert_eq!(call(&socket, &profile(1, OWNER, "Boss", &[], 0)).0, 200);
    {
        let mut keeper = web.keeper();
        keeper.rows[0]["delivery"] = json!("confirmed");
        // The look-up would take all the time there is, and the profile needs more than is kept back.
        keeper.ack_delay = Some(std::time::Duration::from_secs(25));
        keeper.profile_delay = Some(std::time::Duration::from_secs(2));
    }
    let mine = state(&socket, OWNER);
    assert_eq!(mine["profile"]["name"], "Boss", "{mine}");
    assert_eq!(mine["answers"]["demo:ASK"]["taken_known"], false, "{mine}");
}

const SPEC: &str = include_str!("../../../../docs/specs/WEB-LOGIN-AND-USER-PROFILES.md");

/// What the web server of the hand-over serves a login: by its `map` blocks, where a plain
/// string ignores the case of letters and `~` marks a pattern that does not, and the `if`s of
/// its location of the data files.
fn served(nginx: &str, login: &str) -> String {
    let unquoted = |word: &str| word.trim_end_matches(';').trim_matches('"').to_owned();
    let mut values = std::collections::BTreeMap::new();
    for block in nginx.split("map $http_remote_user ").skip(1) {
        let (name, rest) = block.split_once(" {").unwrap();
        let entries = rest.split_once('}').unwrap().0.lines();
        let mut value = String::new();
        for entry in entries.map(|line| line.split('#').next().unwrap().trim()) {
            let Some((key, held)) = entry.split_once(char::is_whitespace) else {
                continue;
            };
            let key = key.trim_matches('"');
            let matches = match key.strip_prefix('~') {
                Some(pattern) => regex::Regex::new(pattern).unwrap().is_match(login),
                None => key.eq_ignore_ascii_case(login),
            };
            if key == "default" || matches {
                value = unquoted(held.trim());
            }
            if key != "default" && matches {
                break;
            }
        }
        values.insert(name.to_owned(), value);
    }
    let location = nginx
        .split_once("kg-export)\\.json$ {")
        .expect("the location");
    for line in location.1.split_once("\n}").unwrap().0.lines() {
        let Some(rest) = line.trim().strip_prefix("if (") else {
            continue;
        };
        let (condition, action) = rest.split_once(')').unwrap();
        let [name, operator, wanted] = condition.split_whitespace().collect::<Vec<_>>()[..] else {
            panic!("{condition}");
        };
        if (values[name] == unquoted(wanted)) != (operator == "=") {
            continue;
        }
        if action.contains("return 403") {
            return "refused".into();
        }
        let folder = action.split_once("/readers/").expect("a rewrite").1;
        let variable = folder.split_once("$uri").unwrap().0;
        return format!("readers/{}", values[variable]);
    }
    "the whole plan".into()
}

#[test]
fn the_hand_over_serves_each_login_its_own_files_and_no_other() {
    let nginx = SPEC.split_once("```nginx").unwrap().1;
    let nginx = nginx.split_once("```").unwrap().0;
    for (login, expected) in [
        ("owner", "the whole plan"),
        ("guest", "readers/guest"),
        ("Guest", "refused"),
        ("OWNER", "refused"),
        ("guests", "refused"),
        ("stranger", "refused"),
        ("", "refused"),
    ] {
        assert_eq!(served(nginx, login), expected, "{login}");
    }
    // A reader may bear the name of a role or of a value of the example.
    for name in ["all", "reader"] {
        let added: String = nginx
            .lines()
            .flat_map(|line| {
                let added = line.contains("guest").then(|| line.replace("guest", name));
                [Some(line.to_owned()), added].into_iter().flatten()
            })
            .map(|line| line + "\n")
            .collect();
        assert_eq!(served(&added, name), format!("readers/{name}"));
    }
}

#[test]
fn the_hand_over_asks_the_login_proxy_for_the_save_of_a_profile_and_checks_it() {
    let hand_over = SPEC.split_once("\n## Hand-over").unwrap().1;
    let hand_over = hand_over.split_once("\n## ").unwrap().0;
    let (steps, check) = hand_over.split_once("Live check").unwrap();
    for part in [steps, check] {
        assert!(part.contains("`POST /next/api/profile`"), "{part}");
    }
}

#[test]
fn the_save_of_a_profile_is_declared_and_documented() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let file = root.join("capabilities.d/WEB-LOGIN-AND-USER-PROFILES.toml");
    let declared = std::fs::read_to_string(file).expect("the declaration of the change");
    let declared: toml::Table = toml::from_str(&declared).unwrap();
    let entry = declared["POST /next/api/profile"]["documentation"]
        .as_str()
        .unwrap();
    let (document, section) = entry.split_once('#').unwrap();
    let text = std::fs::read_to_string(root.join(document)).unwrap();
    let found = text
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .any(|title| {
            let anchor = title.to_lowercase().replace(' ', "-").replace(',', "");
            anchor == section
        });
    assert!(found, "{entry}");
}
