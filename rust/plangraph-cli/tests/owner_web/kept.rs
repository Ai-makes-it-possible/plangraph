//! WEB-SAVE-PROOF: a saved answer is kept over the whole way that we own.
//! It needs the built page, Chromium, PostgreSQL server tools and psycopg:
//! `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --features web-save-proof --test owner_web -- --exact kept::a_save_is_kept --nocapture`
use super::kept_parts::{plangraph, relay, Keeper, Proxy, Service, CONFIG_ENV};
use super::support::{config_text, own_uid, secret, send, Request};
use plangraph_cli::owner_web::{bind, serve, Config};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

#[test]
fn a_stopped_proxy_lets_go_of_what_its_control_holds() {
    let proxy = Proxy::bind();
    let origin = proxy.origin.clone();
    let held = Arc::new(());
    let inside = held.clone();
    let control = move |_: &str| json!({"parts": Arc::strong_count(&inside)});
    let serving = proxy.serve(
        Default::default(),
        PathBuf::new(),
        Arc::default(),
        Box::new(control),
    );
    let address = origin.strip_prefix("http://").unwrap();
    let mut client = TcpStream::connect(address).unwrap();
    write!(
        client,
        "GET /__test__/x HTTP/1.1\r\nHost: {address}\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    client.read_to_string(&mut reply).unwrap();
    assert!(reply.ends_with(r#"{"parts":2}"#), "{reply}");
    drop(serving);
    assert_eq!(Arc::strong_count(&held), 1);
}

#[test]
fn the_documented_command_runs_from_the_root_of_the_repository() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in [
        "docs/owner-web.md",
        "docs/specs/WEB-SAVE-PROOF.md",
        "rust/plangraph-cli/tests/owner_web/kept.rs",
    ] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let commands: Vec<&str> = text
            .lines()
            .map(|line| line.trim_start_matches(['/', '!', ' ', '`']))
            .filter(|line| line.starts_with("cargo test") && line.contains("kept::a_save_is_kept"))
            .collect();
        assert_eq!(commands.len(), 1, "{file}");
        let manifest = commands[0].split("--manifest-path ").nth(1);
        let manifest = manifest.and_then(|rest| rest.split(' ').next());
        assert!(
            manifest.is_some_and(|path| root.join(path).is_file()),
            "{file}: {}",
            commands[0]
        );
    }
}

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
    asked["choices"] = choices;
    let mut goal = item("GOAL", "goal");
    goal["depends_on"] = json!(["demo:ASK", "demo:LANE"]);
    json!({"items": [goal, asked, item("LANE", "lane")]})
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
    let mut child = plangraph()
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

/// Verify that the browser's acknowledged answer survives Keeper and service interruptions.
#[test]
#[cfg_attr(
    not(feature = "web-save-proof"),
    ignore = "needs the page, Chromium and PostgreSQL"
)]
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
    secret(&root.join("token"), keeper.token("owner-web"));
    let config = root.join("service.toml");
    std::fs::write(&config, &text).unwrap();
    the_binary_closes_others(&root, &text);

    let ui = std::env::var_os("OWNER_WEB_KEPT_UI").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui"),
        PathBuf::from,
    );
    let report = root.join("playwright.json");
    let login = Arc::new(Mutex::new("owner".to_owned()));
    let mut service = Service::new(config, socket.clone());
    let keeper = Arc::new(Mutex::new(keeper));
    let parts = keeper.clone();
    let control = move |order: &str| {
        let mut keeper = parts.lock().unwrap();
        match order {
            "restart" => {
                keeper.start();
                service.restart();
            }
            "keeper-down" => keeper.stop(),
            "keeper-up" => keeper.start(),
            "lose-reply" => lose.next.store(true, Ordering::SeqCst),
            "lost" => return json!({"replies": lose.replies.load(Ordering::SeqCst)}),
            "answers" => return keeper.owner(&["answers", "--json"]),
            "rows" => return keeper.call("messages?trace_id=owner-answer", None),
            other => panic!("unknown order {other}"),
        }
        json!({})
    };
    let _serving = proxy.serve([data, ui.join("dist")], socket, login, Box::new(control));

    let status = Command::new("node")
        .args([
            "node_modules/@playwright/test/cli.js",
            "test",
            "--project=kept",
            "--reporter=list,json",
        ])
        .current_dir(&ui)
        .env("OWNER_WEB_KEPT_BASE", &origin)
        .env("PLAYWRIGHT_JSON_OUTPUT_FILE", &report)
        .status()
        .expect("node runs the browser's part");
    assert!(status.success(), "the browser's part failed");
    let results: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    assert_eq!(
        results["stats"]["expected"], 1,
        "expected one passing browser test"
    );
    assert_eq!(
        results["stats"]["skipped"], 0,
        "the browser test was skipped"
    );
    drop(keeper);
}
