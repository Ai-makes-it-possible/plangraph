//! T7: the keeper of this checkout with a real database, the service and the built command.
use super::keeper_postgres::{self, KeeperCommand};
use super::support::{answer, config_text, own_uid, secret, send, uuid, Request};
use plangraph_cli::owner_web::{bind, body_bytes, serve, Config};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

/// Starts the keeper's own server with three principals and waits for the end of its input.
const KEEPER: &str = r#"
import json, sys, threading
from pathlib import Path
from plangraph.keeper import api, auth, config, db
from plangraph.keeper.store import Store

root = Path(sys.argv[1])
connection = db.open_db(root / "keeper.db", create=True)
tokens = {name: auth.add_principal(connection, name, role, [])
          for name, role in (("owner-web", "worker"), ("router", "router"), ("receiver", "worker"))}
settings = root / "keeper.json"
settings.write_text(json.dumps({"db": str(root / "keeper.db"), "bind": "127.0.0.1:0"}))
settings.chmod(0o600)
server = api.make_server(Store(connection), config.load_config(settings), port=0)
threading.Thread(target=server.serve_forever, daemon=True).start()
url = f"http://127.0.0.1:{server.server_address[1]}"
print(json.dumps({"url": url, "tokens": tokens}), flush=True)
sys.stdin.read()
server.shutdown()
"#;

/// The fixture may be skipped only where the environment names no database.
fn require_no_database(env: impl Fn(&str) -> Option<OsString>) {
    let named = [
        "PLANGRAPH_TEST_PG_DSN",
        "PG_BIN",
        "PLANGRAPH_TEST_PG_PYTHONPATH",
    ]
    .into_iter()
    .find(|name| env(name).is_some_and(|value| !value.is_empty()));
    if let Some(name) = named {
        panic!("{name} names a database and the keeper fixture cannot use it; see the SKIP line");
    }
}

#[test]
#[should_panic(expected = "names a database")]
fn a_named_server_folder_is_not_skipped() {
    require_no_database(|name| (name == "PG_BIN").then(|| "/nowhere".into()));
}

#[test]
#[should_panic(expected = "names a database")]
fn a_named_database_is_not_skipped() {
    require_no_database(|name| (name == "PLANGRAPH_TEST_PG_DSN").then(|| "host=x".into()));
}

#[test]
fn without_a_named_database_the_fixture_may_be_skipped() {
    require_no_database(|name| (name == "PG_BIN").then(OsString::new));
}

struct RealKeeper {
    url: String,
    tokens: Value,
    child: Child,
    _command: KeeperCommand,
}

impl RealKeeper {
    fn start(root: &Path) -> Option<Self> {
        let Some(mut command) = keeper_postgres::command() else {
            require_no_database(|name| std::env::var_os(name));
            return None;
        };
        command
            .arg(KEEPER)
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let started: Value = serde_json::from_str(&line).expect("the keeper started");
        Some(Self {
            url: started["url"].as_str().unwrap().into(),
            tokens: started["tokens"].clone(),
            child,
            _command: command,
        })
    }

    fn token(&self, who: &str) -> &str {
        self.tokens[who].as_str().unwrap()
    }

    fn call(&self, who: &str, verb: &str, body: Option<&Value>) -> (u16, Value) {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .build()
            .into();
        let url = format!("{}/v1/{verb}", self.url);
        let bearer = format!("Bearer {}", self.token(who));
        let mut response = match body {
            Some(body) => agent
                .post(url)
                .header("Authorization", bearer)
                .send_json(body)
                .unwrap(),
            None => agent
                .get(url)
                .header("Authorization", bearer)
                .call()
                .unwrap(),
        };
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_string().unwrap();
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    fn row(&self, seq: &Value) -> Value {
        let (status, page) = self.call("router", &format!("messages?seq={seq}"), None);
        assert_eq!(status, 200, "{page}");
        page["rows"][0].clone()
    }

    /// Run `plangraph owner …` with the profile of one principal.
    fn owner(&self, root: &Path, who: &str, args: &[&str]) -> Output {
        let token = root.join(format!("{who}.token"));
        secret(&token, self.token(who));
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .arg("owner")
            .args(args)
            .env("HOME", root)
            .env("PG_URL", &self.url)
            .env("PG_TOKEN_FILE", token)
            .env_remove("PLANGRAPH_ENV_FILE")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .output()
            .unwrap()
    }
}

impl Drop for RealKeeper {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

fn printed(output: &Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn item(id: &str, kind: &str) -> Value {
    json!({"project": "demo", "id": id, "kind": kind, "title": id,
        "description": "Why: try the write path\nHow: answer it", "track": "T0", "owner": "owner",
        "estimate_h": 1, "done_criteria": "answered", "evidence_kinds": ["any"]})
}

#[test]
fn real_keeper_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let Some(keeper) = RealKeeper::start(root) else {
        return;
    };
    let mut question = item("ASK", "question");
    question["choices"] =
        json!({"options": [{"id": "yes", "label": "Yes"}, {"id": "no", "label": "No"}]});
    // The keeper refuses a plan whose items have no path to a goal item.
    let mut goal = item("GOAL", "goal");
    goal["depends_on"] = json!(["demo:ASK", "demo:LANE", "demo:MANY"]);
    // The keeper has no field for several answers; the description says it.
    let mut many = item("MANY", "question");
    many["choices"] = question["choices"].clone();
    many["description"] = json!("Why: pick\nDecision parts:\nSeveral answers: yes");
    let items = json!({"items": [goal, question, many, item("LANE", "lane")]});
    let (status, body) = keeper.call("router", "create_items", Some(&items));
    assert_eq!(status, 200, "{body}");

    let socket = root.join("owner.sock");
    let file = root.join("owner-web.toml");
    let text = config_text(root, &keeper.url, &socket, "[\"demo\"]");
    std::fs::write(&file, text.replace("demo-lead", "receiver")).unwrap();
    secret(&root.join("token"), keeper.token("owner-web"));
    let config = Config::load(&file, root).unwrap();
    let listener = bind(&config).unwrap();
    std::thread::spawn(move || serve(listener, config, own_uid).unwrap());
    // The page computes `shown` from the snapshot; the service compares with `show`.
    let web = |mut request: Request| {
        if request.path == "/next/api/answer" {
            let key = serde_json::from_str::<Value>(&request.body).unwrap()["key"].clone();
            let (_, snapshot) = keeper.call("router", "snapshot", None);
            let items = snapshot["items"].as_array().unwrap();
            request = request.showing(items.iter().find(|item| item["key"] == key).unwrap());
        }
        send(&socket, &request).unwrap()
    };
    let state = || web(Request::get("/next/api/state"));

    let stale = send(&socket, &answer(9, "demo:ASK", &["yes"], "", 0)).unwrap();
    assert_eq!(
        (stale.0, &stale.1["changed"], &stale.1["question"]["title"]),
        (409, &json!(true), &json!("ASK")),
        "{stale:?}"
    );
    let (status, both) = web(answer(7, "demo:MANY", &["yes", "no"], "", 0));
    assert_eq!((status, &both["saved"]), (200, &json!(true)), "{both}");
    let (status, two) = web(answer(8, "demo:ASK", &["yes", "no"], "", 0));
    assert_eq!(status, 422, "{two}");

    let (status, saved) = web(answer(1, "demo:ASK", &["yes"], "", 0));
    assert_eq!((status, &saved["saved"]), (200, &json!(true)), "{saved}");
    assert_eq!(
        (&saved["to"], &saved["delivery"]),
        (&json!("receiver"), &json!("unconfirmed"))
    );
    let seq = saved["seq"].clone();
    let row = keeper.row(&seq);
    assert_eq!(
        (&row["posted_by"], &row["from"]),
        (&json!("owner-web"), &json!("owner-web"))
    );
    assert_eq!(row["body"]["login"], "owner");
    let (status, read) = state();
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["answers"]["demo:ASK"]["item_changed"], false, "{read}");
    assert_eq!(
        read["answers"]["demo:MANY"]["item_changed"], false,
        "{read}"
    );

    let listed = printed(&keeper.owner(root, "router", &["answers", "--json"]));
    assert_eq!(listed["answers"][1]["options"], json!(["yes"]), "{listed}");
    let number = seq.to_string();
    let take = ["answers", "--take", &number, "--json"];
    let refused = keeper.owner(root, "router", &take);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("addressee"),
        "{refused:?}"
    );
    assert_eq!(state().1["answers"]["demo:ASK"]["delivery"], "unconfirmed");
    let taken = printed(&keeper.owner(root, "receiver", &take));
    assert_eq!(taken["answers"][0]["item_changed"], false, "{taken}");
    assert_eq!(state().1["answers"]["demo:ASK"]["delivery"], "confirmed");

    for (verb, body) in [
        ("claim", json!({"key": "demo:LANE"})),
        (
            "edit_definition",
            json!({"key": "demo:ASK", "fields": {"title": "other"}}),
        ),
        ("set_priority", json!({"key": "demo:ASK", "n": 5})),
    ] {
        let (status, body) = keeper.call("owner-web", verb, Some(&body));
        assert_eq!(status, 403, "{verb}: {body}");
    }

    // The byte limit of the service is the keeper's: letters outside ASCII take six bytes.
    let (status, probe) = web(answer(2, "demo:ASK", &[], "probe", seq.as_i64().unwrap()));
    assert_eq!(status, 200, "{probe}");
    let room = 4096 - (body_bytes(&keeper.row(&probe["seq"])["body"]) - "probe".len());
    let text = "é".repeat(room / 6) + &"x".repeat(room % 6);
    let (status, full) = web(answer(
        3,
        "demo:ASK",
        &[],
        &text,
        probe["seq"].as_i64().unwrap(),
    ));
    assert_eq!(status, 200, "{full}");
    let mut stored = keeper.row(&full["seq"])["body"].clone();
    assert_eq!(body_bytes(&stored), 4096);
    let longer = format!("{text}x");
    let (status, refusal) = web(answer(
        4,
        "demo:ASK",
        &[],
        &longer,
        full["seq"].as_i64().unwrap(),
    ));
    assert_eq!(
        (status, &refusal["reason"]),
        (422, &json!("characters too many in the text: 1"))
    );
    stored["text"] = json!(longer);
    let message = json!({"from": "owner-web", "to": "receiver", "trace_id": "owner-answer",
        "key": "demo:ASK", "body": stored, "msg_id": uuid(99)});
    let (status, body) = keeper.call("owner-web", "post_message", Some(&message));
    assert_eq!(status, 413, "{body}");

    let order = json!({"request_id": uuid(5), "order": ["tools", "demo"], "replaces": 0});
    let (status, saved) = web(Request::post("/next/api/order", &order));
    assert_eq!(
        (status, &saved["to"]),
        (200, &json!("owner-log")),
        "{saved}"
    );
    let read = printed(&keeper.owner(root, "router", &["order", "--json"]));
    assert_eq!(
        (&read["order"], &read["login"]),
        (&order["order"], &json!("owner"))
    );
    let undo = json!({"request_id": uuid(6), "replaces": saved["seq"]});
    let (status, undone) = web(Request::post("/next/api/undo", &undo));
    assert_eq!(
        (status, &undone["value"]),
        (200, &json!(["demo"])),
        "{undone}"
    );
    let read = printed(&keeper.owner(root, "receiver", &["order", "--json"]));
    assert_eq!(read["order"], json!(["demo"]));

    // An old name and the key it was stored under are one item to the principal of the service.
    let moved = json!({"key": "demo:MANY", "new_project": "tools"});
    let (status, body) = keeper.call("router", "rehome", Some(&moved));
    assert_eq!(status, 200, "{body}");
    for _ in 0..2 {
        let (status, body) = web(answer(10, "demo:MANY", &["no"], "", 0));
        assert_eq!((status, &body["saved"]), (200, &json!(true)), "{body}");
    }
}
