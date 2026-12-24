//! WEB-SAVE-PROOF: a saved answer is kept, over the whole way that we own. Run by hand, since it
//! needs the built page, a Chromium, PostgreSQL server tools and psycopg in one place:
//! `cargo test --locked -p plangraph-cli --test owner_web -- --ignored --exact kept::a_save_is_kept --nocapture`
use super::kept_parts::{relay, Keeper, Proxy, Service, CONFIG_ENV};
use super::support::{config_text, own_uid, secret, send, Request};
use plangraph_cli::owner_web::{bind, serve, Config};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// The process of the service in the test below; alone it does nothing.
#[test]
#[ignore = "a part of a_save_is_kept"]
fn the_service_of_the_kept_test() {
    let Some(file) = std::env::var_os(CONFIG_ENV).map(PathBuf::from) else {
        return;
    };
    let config = Config::load(&file, file.parent().unwrap()).unwrap();
    let listener = bind(&config).unwrap();
    serve(listener, config, own_uid).unwrap();
}

fn item(id: &str, kind: &str) -> Value {
    json!({"project": "demo", "id": id, "kind": kind, "title": id,
        "description": "Why: try the write path\nHow: answer it", "track": "T0", "owner": "owner",
        "estimate_h": 1, "done_criteria": "answered", "evidence_kinds": ["any"]})
}

fn items() -> Value {
    let choices = json!({"options": [{"id": "yes", "label": "Yes", "consequence": "It is done."},
        {"id": "no", "label": "No", "consequence": "It stays."}]});
    let mut asked = item("ASK", "question");
    asked["choices"] = choices.clone();
    let mut tried = item("TRY", "question");
    tried["choices"] = choices;
    let mut goal = item("GOAL", "goal");
    goal["depends_on"] = json!(["demo:ASK", "demo:TRY", "demo:LANE"]);
    json!({"items": [goal, asked, tried, item("LANE", "lane")]})
}

/// The installed command starts on the same settings and closes a peer that is not the proxy.
fn the_binary_closes_others(root: &Path, text: &str) {
    // SAFETY: getuid cannot fail and has no preconditions.
    let other = unsafe { libc::getuid() } + 1;
    let socket = root.join("binary.sock");
    let file = root.join("binary.toml");
    let text = text
        .replace("proxy_uid = 4000000", &format!("proxy_uid = {other}"))
        .replace("service.sock", "binary.sock");
    std::fs::write(&file, text).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["owner", "serve", "--config"])
        .arg(&file)
        .env("HOME", root)
        .env_remove("PLANGRAPH_ENV_FILE")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(
            std::time::Instant::now() < end,
            "the binary does not listen"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let reply = send(&socket, &Request::get("/next/api/state"));
    let _ = child.kill();
    let _ = child.wait();
    assert!(reply.is_none(), "{reply:?}");
}

#[test]
#[ignore = "by hand: needs a browser, the built page and PostgreSQL"]
fn a_save_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let keeper = Keeper::new(&root);
    keeper.call("create_items", Some(&items()));
    let data = root.join("data");
    std::fs::create_dir(&data).unwrap();
    // The published files: the plan is the keeper's snapshot, which the page is made from.
    let snapshot = keeper.call("snapshot", None).to_string();
    std::fs::write(data.join("plan.json"), snapshot).unwrap();
    std::fs::write(data.join("groups.json"), r#"{"schema":1,"groups":[]}"#).unwrap();

    let proxy = Proxy::bind();
    let origin = proxy.origin.clone();
    let (keeper_url, lose) = relay(keeper.port);
    let socket = root.join("service.sock");
    let text = config_text(&root, &keeper_url, &socket, "[\"demo\"]")
        .replace("https://plan.example.invalid", &origin)
        .replace("demo-lead", "receiver");
    let text = format!("test_login = \"probe\"\ntest_key = \"demo:TRY\"\n{text}");
    secret(&root.join("token"), keeper.token("owner-web"));
    let config = root.join("service.toml");
    std::fs::write(&config, &text).unwrap();
    the_binary_closes_others(&root, &text);

    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    let login = Arc::new(Mutex::new("owner".to_owned()));
    let mut service = Service::new(config, socket.clone());
    let keeper = Arc::new(Mutex::new(keeper));
    let (parts, who) = (keeper.clone(), login.clone());
    let control = move |order: &str| {
        let mut keeper = parts.lock().unwrap();
        match order {
            "restart" => {
                keeper.start();
                service.restart();
            }
            "keeper-down" => keeper.stop(),
            "keeper-up" => keeper.start(),
            "lose-reply" => lose.store(true, Ordering::SeqCst),
            "as-owner" => *who.lock().unwrap() = "owner".into(),
            "as-probe" => *who.lock().unwrap() = "probe".into(),
            "answers" => return keeper.owner(&["answers", "--json"]),
            "tests" => return keeper.owner(&["answers", "--test", "--json"]),
            "rows" => return keeper.call("messages?trace_id=owner-answer", None),
            other => panic!("unknown order {other}"),
        }
        json!({})
    };
    proxy.serve([data, ui.join("dist")], socket, login, Box::new(control));

    let status = Command::new("node")
        .args(["node_modules/@playwright/test/cli.js", "test"])
        .args(["-c", "playwright.kept.config.ts"])
        .current_dir(&ui)
        .env("OWNER_WEB_KEPT_BASE", &origin)
        .status()
        .expect("node runs the browser's part");
    assert!(status.success(), "the browser's part failed");
    drop(keeper);
}
