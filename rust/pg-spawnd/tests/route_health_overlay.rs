//! The health overlay on the production route: a real daemon, a shell route adapter and a
//! loopback gateway.

#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
mod common;
use common::{ChildGuard, McpClient, TempDir};
use pg_worker_core::{executable_test_support::write_executable, run::record_io};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

#[path = "route_health_overlay/review.rs"]
mod review;

/// A loopback gateway that answers every request with `status` and `body`.
struct Gateway {
    url: String,
    /// The head of every request, in order of arrival.
    heads: Arc<Mutex<Vec<String>>>,
}

impl Gateway {
    fn new(status: &'static str, body: String) -> Self {
        Self::delayed(status, body, Duration::ZERO)
    }

    /// Answers after `delay`; the `Date` header names the moment of the answer.
    fn delayed(status: &'static str, body: String, delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let heads = Arc::new(Mutex::new(Vec::new()));
        let seen = heads.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (mut head, mut chunk) = (Vec::new(), [0; 1024]);
                while !head.windows(4).any(|end| end == b"\r\n\r\n") {
                    let Ok(read @ 1..) = stream.read(&mut chunk) else {
                        break;
                    };
                    head.extend_from_slice(&chunk[..read]);
                }
                seen.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&head).into_owned());
                std::thread::sleep(delay);
                let date = chrono::Utc::now().format("%a, %d %b %Y %H:%M:%S GMT");
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nDate: {date}\r\nConnection: close\r\n\
                     Content-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { url, heads }
    }

    /// The health document of a gateway whose window `pool/one` is closed for an hour.
    fn limit() -> String {
        let until = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
        json!({"windows":[{"models":["pool/one"],"rateLimitedUntil":until}]}).to_string()
    }

    fn closed() -> Self {
        Self::new("200 OK", Self::limit())
    }

    fn open() -> Self {
        Self::new("200 OK", json!({"windows":[]}).to_string())
    }

    fn count(&self) -> usize {
        self.heads.lock().unwrap().len()
    }

    /// Every request asked for the health resource with the key file's value as bearer.
    fn assert_authenticated(&self) {
        for head in self.heads.lock().unwrap().iter() {
            let head = head.to_ascii_lowercase();
            assert!(
                head.starts_with("get /api/monitoring/health http/1.1\r\n"),
                "{head}"
            );
            assert!(
                head.contains("\r\nauthorization: bearer fixture-key\r\n"),
                "{head}"
            );
        }
    }
}

fn leg(id: &str, tier: &str, family: &str, harness: &str, model: &str) -> Value {
    json!({"id":id,"tier":tier,"family":family,"harness":harness,"model":model,
           "max_request_tokens":900000})
}

/// `a`, `b` and `c` go to the default gateway, `d` to another one, and `e` straight to codex.
fn legs() -> Vec<Value> {
    vec![
        leg("a", "t1", "x", "opencode", "pool/one"),
        leg("b", "t2", "y", "opencode", "pool/one"),
        leg("c", "t1", "x", "opencode", "pool/two"),
        leg("d", "t1", "z", "opencode", "pool/one"),
        leg("e", "t3", "w", "codex", "pool/one"),
    ]
}

fn plan(legs: &[Value]) -> Value {
    json!({"legs":legs,"first_leg":legs[0],"skipped":[],"note":"kept"})
}

fn provider(default: &Gateway, other: &Gateway, key: &std::path::Path) -> Value {
    let binding = |model: &str, gateway: &str| {
        json!({"model":model,"harness":"opencode","gateway":gateway,
               "breaker":null,"window_model":model})
    };
    json!({"version":1,
        "gateways":{
            "default":{"base_url":default.url,"credential_file":key},
            "other":{"base_url":other.url,"credential_file":key}},
        "legs":{
            "a":binding("pool/one", "default"), "b":binding("pool/one", "default"),
            "c":binding("pool/two", "default"), "d":binding("pool/one", "other")}})
}

struct Fixture {
    state: TempDir,
    _guard: ChildGuard,
    client: McpClient,
}

impl Fixture {
    fn new(adapter_plan: &Value) -> Self {
        let state = TempDir::new();
        let script = state.path().join("adapter");
        write_executable(
            &script,
            format!("#!/bin/sh\nprintf '%s' '{adapter_plan}'\n"),
        );
        // Every spawn answers with the same finished review.
        let frame = state.path().join("frame");
        let answer = json!({"type":"result","is_error":false,
            "result":"FILES READ: src/lib.rs\nVERDICT: PASS"});
        std::fs::write(&frame, format!("{answer}\n")).unwrap();
        let spec = state.path().join("spec");
        let launched = json!({"argv":["/bin/cat", frame], "cwd":state.path(), "env":{},
            "prompt":"review", "stdin":"review"});
        std::fs::write(&spec, launched.to_string()).unwrap();
        let launch = state.path().join("launch");
        write_executable(
            &launch,
            format!("#!/bin/sh\ncat >/dev/null\ncat '{}'\n", spec.display()),
        );
        let socket = state.path().join("socket");
        let mut command = std::process::Command::new(binary::spawnd());
        command
            .args(["serve", "--no-scope", "--socket"])
            .arg(&socket)
            .arg("--state")
            .arg(state.path())
            .env("PLANGRAPH_HOST", "local")
            .env("XDG_CONFIG_HOME", state.path().join("config"))
            .env("PLANGRAPH_SITE_CONFIG", state.path().join("site.toml"))
            .env("PG_SPAWND_ADAPTER", script)
            .env("PG_SPAWND_LAUNCH_CMD", launch);
        for name in [
            "OMNIROUTE_BASE_URL",
            "PLANGRAPH_GATEWAY_URL",
            "PLANGRAPH_GATEWAY_LOG_TOKEN_FILE",
            "PLANGRAPH_RELIABILITY_HEALTH",
            "PLANGRAPH_RELIABILITY_ROUTE_GATE",
        ] {
            command.env_remove(name);
        }
        let guard = ChildGuard {
            child: command.spawn().unwrap(),
        };
        let mut client = McpClient::connect(&socket);
        client.initialize();
        Self {
            state,
            _guard: guard,
            client,
        }
    }

    fn key(&self) -> PathBuf {
        let path = self.state.path().join("gateway.key");
        record_io::atomic_write_private(&path, b"fixture-key\n").unwrap();
        path
    }

    fn configure(&self, config: &Value) {
        let path = self.state.path().join("config/plangraph/reliability.json");
        record_io::atomic_write_private(&path, config.to_string().as_bytes()).unwrap();
    }

    fn call(&mut self, verb: &str, args: Value) -> Value {
        self.client.request(
            "tools/call",
            json!({"name":format!("plangraph_agent_{verb}"),"arguments":args}),
        )
    }

    fn route(&mut self, extra: Value) -> String {
        let mut args = json!({"card":{"estimate_tokens":1000},"role":"implement"});
        for (name, value) in extra.as_object().unwrap() {
            args[name] = value.clone();
        }
        let reply = self.call("route", args);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The decision journal's rows, oldest first.
    fn journal(&self) -> Vec<Value> {
        let directory = self.state.path().join("health-overlay");
        let Ok(entries) = std::fs::read_dir(directory) else {
            return Vec::new();
        };
        entries
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
            .flat_map(|path| {
                let text = std::fs::read_to_string(path).unwrap();
                text.lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect::<Vec<Value>>()
            })
            .collect()
    }
}

fn ids(plan: &Value, field: &str) -> Vec<String> {
    plan[field]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row.as_str().or_else(|| row["id"].as_str()))
        .map(|id| id.unwrap().to_owned())
        .collect()
}

fn switches(health: &str, gate: &str, provider: &Value) -> Value {
    json!({"health":health,"route_gate":gate,"health_provider":provider})
}

#[test]
fn route_health_switch_preserves_adapter_or_applies_exact_projection() {
    let (default, other) = (Gateway::closed(), Gateway::open());
    let adapter = plan(&legs());
    let mut f = Fixture::new(&adapter);
    let provider = provider(&default, &other, &f.key());

    // Off, by absence and by name: the adapter's bytes and no gateway request.
    let plain = f.route(json!({}));
    f.configure(&switches("off", "on", &provider));
    assert_eq!(f.route(json!({})), plain);
    assert_eq!((default.count(), other.count()), (0, 0));
    assert!(f.journal().is_empty());

    // Requested on without the route gate: refused, nothing read.
    f.configure(&switches("on", "shadow", &provider));
    assert_eq!(f.route(json!({})), plain);
    assert_eq!((default.count(), other.count()), (0, 0));
    let refused = f.journal().pop().unwrap();
    assert_eq!(refused["status"], "activation_refused");
    assert_eq!(refused["projected_leg_ids"], json!([]));

    f.configure(&switches("shadow", "on", &provider));
    assert_eq!(f.route(json!({})), plain);
    assert_eq!((default.count(), other.count()), (1, 1));
    default.assert_authenticated();
    other.assert_authenticated();
    let row = f.journal().pop().unwrap();
    assert_eq!(row["status"], "computed");
    assert_eq!(row["requested_mode"], "shadow");
    assert_eq!(row["original_leg_ids"], json!(["a", "b", "c", "d", "e"]));
    assert_eq!(row["would_drop"], json!(["a", "b"]));
    assert_eq!(row["projected_leg_ids"], json!(["c", "d", "e"]));
    assert_eq!(row["causes"][0]["reason"], "provider_limit");

    // One shared window closes its members only; the same model on another gateway and
    // directly stays.
    f.configure(&switches("on", "on", &provider));
    let applied: Value = serde_json::from_str(&f.route(json!({}))).unwrap();
    assert_eq!(ids(&applied, "legs"), ["c", "d", "e"]);
    assert_eq!(applied["first_leg"]["id"], "c");
    assert_eq!(applied["note"], "kept");
    assert_eq!(
        applied["skipped"][0],
        json!({"leg":"a","reason":"health_open"})
    );
    assert_eq!(
        (default.count(), other.count()),
        (1, 1),
        "cached for a minute"
    );

    // A named leg is the caller's choice.
    let rows = f.journal().len();
    assert!(f.route(json!({"leg":"a"})).contains("\"id\":\"a\""));
    assert_eq!(f.journal().len(), rows);
}

#[test]
fn route_health_applies_a_limit_read_across_a_second_boundary() {
    let slow = Duration::from_millis(1100);
    let default = Gateway::delayed("200 OK", Gateway::limit(), slow);
    let other = Gateway::open();
    let mut f = Fixture::new(&plan(&legs()));
    let provider = provider(&default, &other, &f.key());
    f.configure(&switches("on", "on", &provider));
    let applied: Value = serde_json::from_str(&f.route(json!({}))).unwrap();
    assert_eq!(ids(&applied, "legs"), ["c", "d", "e"], "{applied}");
}

#[test]
fn route_health_never_drops_the_last_leg() {
    let gateway = Gateway::closed();
    let other = Gateway::open();
    let adapter = plan(&legs()[..2]);
    let mut f = Fixture::new(&adapter);
    let provider = provider(&gateway, &other, &f.key());
    let plain = f.route(json!({}));
    f.configure(&switches("on", "on", &provider));
    assert_eq!(f.route(json!({})), plain);
    let row = f.journal().pop().unwrap();
    assert_eq!(row["status"], "unavailable");
    assert_eq!(row["projected_leg_ids"], json!([]));
}

#[test]
fn route_health_prunes_a_closed_review_seat_from_every_launch_list() {
    let (default, other) = (Gateway::closed(), Gateway::open());
    let legs = legs();
    let mut adapter = plan(&legs);
    adapter["review_seats"] = json!([legs[0], legs[3]]);
    adapter["seat_coverage"] = json!([{"leg":"a"}, {"leg":"d"}]);
    adapter["smart_review_candidates"] = json!(["a", "d"]);
    let mut f = Fixture::new(&adapter);
    let provider = provider(&default, &other, &f.key());
    f.configure(&switches("on", "on", &provider));
    let applied: Value = serde_json::from_str(&f.route(json!({"role":"review"}))).unwrap();
    assert_eq!(ids(&applied, "review_seats"), ["d"]);
    assert_eq!(applied["seat_coverage"], json!([{"leg":"d"}]));
    assert_eq!(applied["smart_review_candidates"], json!(["d"]));
    assert_eq!(applied["first_leg"]["id"], "d");
}

#[test]
fn route_health_ignores_a_failed_read_and_survives_a_failed_journal() {
    let other = Gateway::open();
    let broken = Gateway::new("500 Internal Server Error", "{}".into());
    let adapter = plan(&legs());
    let mut f = Fixture::new(&adapter);
    let provider = provider(&broken, &other, &f.key());
    let plain = f.route(json!({}));
    f.configure(&switches("on", "on", &provider));
    assert_eq!(f.route(json!({})), plain);
    assert_eq!(broken.count(), 1);
    let row = f.journal().pop().unwrap();
    assert_eq!(row["would_drop"], json!([]));
    assert_eq!(row["causes"][0]["reason"], "provider_unavailable");

    // A file where the journal directory belongs: the answer is the same.
    let directory = f.state.path().join("health-overlay");
    std::fs::remove_dir_all(&directory).unwrap();
    record_io::atomic_write_private(&directory, b"").unwrap();
    f.configure(&switches("shadow", "on", &provider));
    assert_eq!(f.route(json!({})), plain);
}

#[test]
fn route_health_folds_existing_evidence_before_dropping() {
    let legs = [
        leg("a", "t1", "x", "codex", "m-a"),
        leg("b", "t1", "y", "codex", "m-b"),
    ];
    let mut f = Fixture::new(&plan(&legs));
    let plain = f.route(json!({}));
    let now = chrono::Utc::now().timestamp();
    let key = |model: &str| json!({"leg_key":model,"route_key":model});
    let row = |model: &str, ts: i64, outcome: &str, attempt: u64| {
        let mut row = key(model);
        row["role"] = json!("implement");
        row["ts"] = json!(ts);
        row["outcome"] = json!(outcome);
        row["run_id"] = json!(format!("run-{attempt}"));
        row["attempt"] = json!(attempt);
        row["reset_at"] = json!(now + 3600);
        format!("{row}\n")
    };
    f.configure(&json!({"health":"on","route_gate":"on"}));
    assert_eq!(
        f.route(json!({})),
        plain,
        "no evidence, no provider: no change"
    );
    let path = f.state.path().join("evidence/rows.jsonl");
    let rows = row("m-a", now - 10, "QUOTA", 1);
    record_io::atomic_write_private(&path, rows.as_bytes()).unwrap();
    let applied: Value = serde_json::from_str(&f.route(json!({}))).unwrap();
    assert_eq!(ids(&applied, "legs"), ["b"], "{applied}");
    assert_eq!(applied["first_leg"]["id"], "b");
}
