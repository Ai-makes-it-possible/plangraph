//! Native daemon contract against the frozen Keeper schema and additive deployment state.
#[path = "native/client.rs"]
mod client;
#[path = "native/close.rs"]
mod close;
use crate::{keeper_postgres, test_python};
use plangraph_cli::keeper_deployment_schema::INSTALL;
use postgres::{Client, NoTls};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Keeper {
    root: tempfile::TempDir,
    postgres: keeper_postgres::KeeperCommand,
    schema: String,
    config: PathBuf,
    db: Client,
    child: Option<Child>,
    base: String,
    router: String,
    agent: ureq::Agent,
}

impl Keeper {
    fn new() -> Option<Self> {
        let postgres = keeper_postgres::command()?;
        let dsn = postgres
            .get_envs()
            .find_map(|(key, value)| (key == "PG_DSN").then_some(value).flatten()?.to_str())
            .unwrap();
        let db = Client::connect(dsn, NoTls).unwrap();
        let root = tempfile::tempdir().unwrap();
        let schema = root
            .path()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .replace(|ch: char| !ch.is_ascii_alphanumeric(), "")
            .to_ascii_lowercase();
        let schema = format!("keeper_native_{schema}");
        let config = root.path().join("keeper.json");
        fs::write(
            &config,
            json!({
                "pg_schema": schema, "host":"127.0.0.1", "port":0, "reap_interval":3600
            })
            .to_string(),
        )
        .unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        let marker = root.path().join(".config/plangraph/merge-close.off");
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(marker, "").unwrap();
        let mut keeper = Self {
            root,
            postgres,
            schema,
            config,
            db,
            child: None,
            base: String::new(),
            router: String::new(),
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(5)))
                .proxy(None)
                .build()
                .into(),
        };
        keeper.router = keeper.token(&["init", "--router", "router"]);
        keeper
            .db
            .batch_execute(&format!("SET search_path TO {}", keeper.schema))
            .unwrap();
        Some(keeper)
    }

    fn python_env(&self, command: &mut Command) {
        for (key, value) in self.postgres.get_envs() {
            if let Some(value) = value {
                command.env(key, value);
            } else {
                command.env_remove(key);
            }
        }
        command
            .env("HOME", self.root.path())
            .env("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"))
            .env("PG_KEEPER_PYTHON", test_python::command().get_program())
            // A fixture that sets up a controller writes this file; without it there is no watch.
            .env("PG_LANDING_HOSTS", self.root.path().join("hosts.json"))
            .env_remove("PG_KEEPER_REQUIRE_DEPLOYMENT_SCHEMA");
    }

    fn configure(&self, extra: Value) {
        let mut config: Value = serde_json::from_slice(&fs::read(&self.config).unwrap()).unwrap();
        config
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(&self.config, config.to_string()).unwrap();
    }

    fn token(&self, args: &[&str]) -> String {
        let python = test_python::command();
        let mut command = Command::new(python.get_program());
        self.python_env(&mut command);
        let output = command
            .args(["-m", "plangraph.keeper.cli", "--config"])
            .arg(&self.config)
            .arg("admin")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .find_map(|line| {
                line.split_once("(shown once): ")
                    .map(|(_, token)| token.to_owned())
            })
            .expect("fixture principal token")
    }

    fn start(&mut self) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        self.python_env(&mut command);
        let log = self.root.path().join("daemon.log");
        // The daemon takes port 0 and writes the bound address here.
        let ready = self.root.path().join("ready.json");
        let _ = fs::remove_file(&ready);
        self.child = Some(
            command
                .args(["keeper-policy", "serve-merge-refresh", "--config"])
                .arg(&self.config)
                .arg("--cursor-state")
                .arg(self.root.path().join("cursor.json"))
                .arg("--ready-file")
                .arg(&ready)
                .arg("--python")
                .arg(test_python::command().get_program())
                .stdout(Stdio::null())
                .stderr(fs::File::create(&log).unwrap())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(bytes) = fs::read(&ready) {
                let address: Value = serde_json::from_slice(&bytes).unwrap();
                self.base = format!("http://127.0.0.1:{}", address["port"]);
                let health = self.agent.get(format!("{}/v1/health", self.base)).call();
                if health.is_ok_and(|response| response.status() == 200) {
                    break;
                }
            }
            assert!(
                Instant::now() < deadline
                    && self.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "{}",
                fs::read_to_string(&log).unwrap()
            );
            thread::sleep(Duration::from_millis(30));
        }
    }

    fn request(&self, method: &str, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
        let url = format!("{}{path}", self.base);
        let header = |token| format!("Bearer {token}");
        let mut response = match method {
            "GET" => {
                let mut request = self.agent.get(&url);
                if let Some(token) = token {
                    request = request.header("Authorization", header(token));
                }
                request.call()
            }
            "POST" => {
                let mut request = self.agent.post(&url);
                if let Some(token) = token {
                    request = request.header("Authorization", header(token));
                }
                request.send_json(body)
            }
            _ => panic!("unexpected contract method"),
        }
        .unwrap();
        let status = response.status().as_u16();
        let result = response.body_mut().read_json().unwrap();
        (status, result)
    }

    fn get(&self, path: &str) -> Value {
        let (status, body) = self.request("GET", path, Some(&self.router), Value::Null);
        assert_eq!(status, 200, "{path}: {body}");
        body
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn post(&self, path: &str, data: Value) -> Value {
        let (status, body) = self.request("POST", path, Some(&self.router), data);
        assert_eq!(status, 200, "{path}: {body}");
        body
    }

    /// Submit the graph through the authenticated create route with valid fixture briefs.
    fn define(&self, items: Value) -> Value {
        self.post("/v1/create_items", json!({"items": fixture_items(items)}))
    }
}

/// Keep preview and apply on the same definitions, including the required brief sections.
fn fixture_items(mut items: Value) -> Value {
    for item in items.as_array_mut().unwrap() {
        let mut description = concat!(
            "Why: Exercise Keeper lifecycle rules on a disposable graph.\n",
            "How: Submit the definition and check its lifecycle through Keeper."
        )
        .to_owned();
        // The Keeper refuses an operator task that does not state whether it asks about a live state.
        if item["kind"] == "operator_task" {
            description.push_str("\n\nDecision parts:\nLive: no");
        }
        item["description"] = json!(description);
    }
    items
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.stop();
        self.db
            .batch_execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema))
            .unwrap();
    }
}

#[test]
fn undeployed_view_uses_scoped_obligations_contract_declaration() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/contract");
    let contract: Value =
        serde_json::from_slice(&fs::read(root.join("keeper-contract-v1.json")).unwrap()).unwrap();
    let shared = contract["routes"].as_array().unwrap();
    let native = contract["native_routes"].as_array().unwrap();
    use std::collections::BTreeSet;
    let route_key = |route: &Value| (route["method"].to_string(), route["path"].to_string());
    assert_eq!(shared.len(), 45);
    for (method, path) in [
        ("GET", "/v1/undeployed"),
        ("POST", "/v1/part_review_context"),
        ("POST", "/v1/part_review_reconcile"),
        ("POST", "/v1/part_review_receipts"),
        ("POST", "/v1/claim_watchdog"),
        ("POST", "/v1/claim_batch"),
        ("POST", "/v1/heartbeat_batch"),
    ] {
        assert!(native
            .iter()
            .any(|route| route["method"] == method && route["path"] == path));
    }
    let docs = fs::read_to_string(root.join("keeper-contract-v1-routes.md")).unwrap();
    for route in native {
        let method = route["method"].as_str().unwrap();
        let path = route["path"].as_str().unwrap();
        assert!(docs.contains(&format!("`{method} {path}`")));
        for field in ["request", "response"] {
            if let Some(name) = route[field].as_str() {
                assert!(contract["$defs"][name].is_object(), "{path}: {field}");
            }
        }
    }
    assert_eq!(native.len(), 7);
    assert_eq!(
        shared
            .iter()
            .chain(native)
            .map(route_key)
            .collect::<BTreeSet<_>>()
            .len(),
        52
    );
}

/// Each lease route declares the spawner's extra request and authorization requirements.
#[test]
fn keeper_contract_declares_spawner_lease_routes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/contract");
    let contract: Value =
        serde_json::from_slice(&fs::read(root.join("keeper-contract-v1.json")).unwrap()).unwrap();
    let shared = contract["routes"].as_array().unwrap();
    let native = contract["native_routes"].as_array().unwrap();
    for (path, acquisition) in [
        ("/v1/claim", true),
        ("/v1/claim_batch", true),
        ("/v1/heartbeat", false),
        ("/v1/heartbeat_batch", false),
        ("/v1/release", false),
    ] {
        let route = shared
            .iter()
            .chain(native)
            .find(|route| route["method"] == "POST" && route["path"] == path)
            .unwrap_or_else(|| panic!("missing route {path}"));
        assert!(
            route["roles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|role| role == "spawner"),
            "{path}"
        );
        let conditions = &route["role_conditions"]["spawner"];
        if path == "/v1/claim" {
            assert_eq!(
                route["roles"],
                json!(["l1", "worker", "phase-worker", "spawner"])
            );
        }
        assert_eq!(conditions["required"], json!(["run_id"]), "{path}");
        if acquisition {
            assert_eq!(conditions["setting"], "spawner_claims_enabled", "{path}");
        } else {
            assert_eq!(conditions["claim_binding"], true, "{path}");
            assert!(conditions["setting"].is_null(), "{path}");
        }
        let request = route["request"].as_str().unwrap();
        let schema = &contract["$defs"][request];
        assert!(schema["properties"]["run_id"].is_object(), "{path}");
    }
}

#[test]
fn native_keeper_client_preserves_parser_exit_status() {
    let python = test_python::command();
    let mut client = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    for (key, value) in python.get_envs() {
        match value {
            Some(value) => {
                client.env(key, value);
            }
            None => {
                client.env_remove(key);
            }
        }
    }
    let output = client
        .args(["keeper-policy", "client", "--python"])
        .arg(python.get_program())
        .args(["--", "show"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("the following arguments are required")
    );
}

#[test]
fn undeployed_view_uses_scoped_obligations_native_contract() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    let demo = keeper.token(&[
        "add-principal",
        "demo-reader",
        "--role",
        "l1",
        "--projects",
        "demo",
    ]);
    let other = keeper.token(&[
        "add-principal",
        "other-reader",
        "--role",
        "reviewer",
        "--projects",
        "other",
        "--family",
        "fixture",
    ]);
    use sha2::{Digest, Sha256};
    let unscoped = "fixture-legacy-unscoped";
    let token_hash = format!("{:x}", Sha256::digest(unscoped.as_bytes()));
    // Model a legacy null scope at insert time. The auth trigger forbids changing a scope.
    keeper.db.execute(
        "INSERT INTO principals(name,role,projects,family,token_sha256,active) VALUES ('empty-reader','worker','null','fixture',$1,1)",
        &[&token_hash],
    ).unwrap();
    let denied = keeper.token(&["add-principal", "sweep-reader", "--role", "sweep"]);
    keeper.start();
    // Exercise the new binary before the migration, with the hold in place.
    assert_eq!(
        keeper.get("/v1/ready?fmt=json")["effective_counts"]["completed"],
        0
    );
    keeper.define(json!([
        {"project":"demo","id":"A","title":"Demo","kind":"goal"},
        {"project":"other","id":"A","title":"Other","kind":"goal"}
    ]));
    assert_eq!(keeper.get("/v1/show/demo:A?fmt=json")["state"], "open");
    assert_eq!(
        keeper.get("/v1/snapshot?fmt=json")["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let path = "/v1/undeployed";
    let (status, refusal) = keeper.request("GET", path, None, Value::Null);
    assert_eq!(
        (status, refusal["error"].as_str()),
        (401, Some("forbidden"))
    );
    let (status, refusal) = keeper.request("POST", path, Some(&keeper.router), json!({}));
    assert_eq!(
        (status, refusal["error"].as_str()),
        (405, Some("method_not_allowed"))
    );
    let (status, refusal) = keeper.request("GET", path, Some(&keeper.router), Value::Null);
    assert_eq!(
        (status, refusal["error"].as_str()),
        (503, Some("unavailable"))
    );

    keeper
        .db
        .batch_execute("UPDATE items SET state='done'")
        .unwrap();
    keeper.db.batch_execute(INSTALL).unwrap();
    keeper
        .db
        .batch_execute(
            r#"
        UPDATE keeper_deployment SET disposition='pending',
            duties='[{"host":"fixture","unit":"fixture.service"}]'
    "#,
        )
        .unwrap();
    let route = "/v1/undeployed?host=fixture&unit=fixture.service";
    assert_eq!(
        keeper.get("/v1/undeployed?host=absent&unit=fixture.service")["items"],
        0
    );
    assert_eq!(
        keeper.get("/v1/undeployed?host=fixture&unit=absent.service")["items"],
        0
    );
    let all = keeper.get(route);
    assert_eq!(
        (all["items"].as_u64(), all["pair_count"].as_u64()),
        (Some(2), Some(2))
    );
    assert_eq!(all["holds"], json!([]));
    for (token, key) in [(&demo, "demo:A"), (&other, "other:A")] {
        let (status, report) = keeper.request("GET", route, Some(token), Value::Null);
        assert_eq!(status, 200);
        assert_eq!(report["pair_count"], 1);
        assert_eq!(report["pairs"][0]["key"], key);
    }
    let (status, report) = keeper.request(
        "GET",
        "/v1/undeployed?project=other",
        Some(&demo),
        Value::Null,
    );
    assert_eq!(status, 200);
    assert_eq!(report["items"], 0);
    let (status, report) = keeper.request("GET", route, Some(unscoped), Value::Null);
    assert_eq!(status, 200);
    assert_eq!(report["items"], 0);
    let (status, refusal) = keeper.request("GET", route, Some(&denied), Value::Null);
    assert_eq!(
        (status, refusal["error"].as_str()),
        (403, Some("forbidden"))
    );
}

#[test]
fn deployed_edge_gates_ready_and_claim_yaml_roundtrip() {
    let Some(mut source) = Keeper::new() else {
        return;
    };
    source.db.batch_execute(INSTALL).unwrap();
    source.start();
    source.define(json!([
        {"project":"demo","id":"A","title":"Deploy prerequisite","done_criteria":"Prerequisite is installed"},
        {"project":"demo","id":"B","title":"Run after deployment","done_criteria":"Dependent runs after install","depends_on":["A"],"depends_on_deployed":["A"]},
        {"project":"demo","id":"GOAL","title":"Restore graph","kind":"goal","depends_on":["B"]}
    ]));
    let yaml = source.root.path().join("graph-yaml");
    let admin = |keeper: &Keeper, action: &str, extra: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        keeper.python_env(&mut command);
        let output = command
            .args(["keeper-policy", "client", "--config"])
            .arg(&keeper.config)
            .args(["admin", action])
            .arg(&yaml)
            .args(extra)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    admin(&source, "export", &[]);
    assert!(fs::read_to_string(yaml.join("untracked.yaml"))
        .unwrap()
        .contains("depends_on_deployed:"));
    let mut restored = Keeper::new().unwrap();
    restored.db.batch_execute(INSTALL).unwrap();
    admin(&restored, "import", &["--as", "router"]);
    restored.start();
    assert_eq!(
        restored.get("/v1/show/demo:B?fmt=json")["depends_on_deployed"],
        json!(["demo:A"])
    );
}

#[test]
fn deployed_edge_gates_ready_and_claim_through_native_verbs() {
    let Some(mut keeper) = Keeper::new() else {
        return;
    };
    let worker = keeper.token(&[
        "add-principal",
        "worker",
        "--role",
        "l1",
        "--projects",
        "demo,other",
        "--family",
        "fixture",
    ]);
    keeper.db.batch_execute(INSTALL).unwrap();
    keeper.start();
    let definitions = fixture_items(json!([
        {"project":"demo","id":"TARGET","title":"Target","owner":"first","done_criteria":"Target is installed"},
        {"project":"other","id":"OTHER","title":"Other","owner":"second","done_criteria":"Other lane is complete"},
        {"project":"demo","id":"MOVE","title":"Move","done_criteria":"Rehomed lane is complete","depends_on":["TARGET"],"depends_on_deployed":["TARGET"]},
        {"project":"demo","id":"EDIT","title":"Edit","done_criteria":"Edited lane is complete","depends_on":["TARGET"],"estimate_h": 5, "estimate_src":"fixture"},
        {"project":"demo","id":"TAIL","title":"Tail","done_criteria":"Tail lane is complete","depends_on":["EDIT"],"estimate_h": 5, "estimate_src":"fixture"},
        {"project":"other","id":"GOAL","title":"Finish graph","kind":"goal","depends_on":["OTHER","demo:MOVE","demo:TAIL"]}
    ]));
    let preview = keeper.post(
        "/v1/create_items",
        json!({"items": definitions, "check": true}),
    );
    assert_eq!(
        preview["checked"],
        json!([
            "demo:TARGET",
            "other:OTHER",
            "demo:MOVE",
            "demo:EDIT",
            "demo:TAIL",
            "other:GOAL"
        ])
    );
    assert_eq!(
        keeper
            .db
            .query_one("SELECT count(*) FROM items", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    keeper.post("/v1/create_items", json!({"items": definitions}));
    keeper.post(
        "/v1/edit_definition",
        json!({"key":"demo:EDIT","fields":{"depends_on_deployed":["TARGET"]}}),
    );
    keeper.post(
        "/v1/rehome",
        json!({"key":"demo:MOVE","new_project":"other"}),
    );
    assert_eq!(
        keeper.get("/v1/show/other:MOVE?fmt=json")["depends_on_deployed"],
        json!(["demo:TARGET"])
    );
    keeper
        .db
        .batch_execute(
            r#"
        UPDATE items SET state='done' WHERE key IN ('demo:TARGET','other:OTHER');
        INSERT INTO keeper_deployment(key,epoch,close_seq,disposition)
          SELECT key,epoch,0,'pending' FROM items WHERE key='demo:TARGET';
    "#,
        )
        .unwrap();
    let ready = |keeper: &Keeper| keeper.get("/v1/ready?fmt=json&all=1");
    let available = |report: Value, key: &str| {
        report["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["key"] == key)
    };
    assert!(!available(ready(&keeper), "demo:EDIT"));
    assert!(!available(ready(&keeper), "other:MOVE"));
    assert_eq!(
        keeper.get("/v1/alerts?fmt=json&project=other")["stalled"],
        true
    );
    assert_eq!(
        keeper.get("/v1/blocked?fmt=json")["demo:EDIT"],
        json!(["demo:TARGET"])
    );
    let critical = |keeper: &Keeper| keeper.get("/v1/critical_path?fmt=json&project=demo");
    assert_eq!(critical(&keeper)["keys"], json!([]));
    let (status, refusal) = keeper.request(
        "POST",
        "/v1/claim",
        Some(&worker),
        json!({"key":"demo:EDIT"}),
    );
    assert_eq!(status, 400, "{refusal}");
    assert!(refusal["msg"]
        .as_str()
        .unwrap()
        .contains("demo:TARGET requires deployed"));
    assert_eq!(
        keeper.get("/v1/ready?fmt=json&project=demo&owner=first")["effective_counts"]["completed"],
        1
    );
    assert_eq!(
        keeper.get("/v1/ready?fmt=json&project=demo&owner=second")["effective_counts"]["completed"],
        0
    );
    // HTTP has no snapshot selectors yet; the store test covers selected fields.
    assert_eq!(
        keeper.get("/v1/snapshot?fmt=json")["effective_counts"]["done"],
        2
    );
    keeper
        .db
        .batch_execute(
            "UPDATE keeper_deployment SET disposition='deployed' WHERE key='demo:TARGET'",
        )
        .unwrap();
    assert!(available(ready(&keeper), "demo:EDIT"));
    assert!(available(ready(&keeper), "other:MOVE"));
    assert_eq!(
        keeper.get("/v1/alerts?fmt=json&project=other")["stalled"],
        false
    );
    assert!(keeper
        .get("/v1/blocked?fmt=json")
        .get("demo:EDIT")
        .is_none());
    assert_eq!(critical(&keeper)["keys"], json!(["demo:EDIT", "demo:TAIL"]));
    let (status, claimed) = keeper.request(
        "POST",
        "/v1/claim",
        Some(&worker),
        json!({"key":"demo:EDIT"}),
    );
    assert_eq!(status, 200, "{claimed}");
    assert_eq!(claimed["key"], "demo:EDIT");
    keeper.define(json!([
        {"project":"demo","id":"OPERATOR","title":"Operator input","kind":"operator_task","choices":{
            "options":[
                {"id":"give","label":"Give the input","consequence":"The dependent work can start."},
                {"id":"wait","label":"Wait","consequence":"The dependent work stays blocked."}
            ],
            "default":"wait","blocks":"demo:OPERATOR-GOAL","refs":["item:demo:TARGET"]
        }},
        {"project":"demo","id":"OPERATOR-GOAL","title":"Track operator input","kind":"goal","depends_on":["OPERATOR"]}
    ]));
    let (status, refusal) = keeper.request(
        "POST",
        "/v1/edit_definition",
        Some(&worker),
        json!({
            "key":"demo:EDIT","fields":{"depends_on":["TARGET","OPERATOR"],"depends_on_deployed":[]}
        }),
    );
    assert_eq!(status, 403, "{refusal}");
    assert_eq!(
        keeper.get("/v1/show/demo:EDIT?fmt=json")["depends_on_deployed"],
        json!(["demo:TARGET"])
    );
    keeper.define(json!([
        {"project":"demo","id":"CANCEL","title":"Cancel","done_criteria":"Cancelled lane is complete"},
        {"project":"demo","id":"BLOCK","title":"Block","done_criteria":"Blocked lane is complete","depends_on":["CANCEL"],"depends_on_deployed":["CANCEL"]},
        {"project":"demo","id":"CANCEL-GOAL","title":"Track blocked work","kind":"goal","depends_on":["BLOCK"]}
    ]));
    keeper.post(
        "/v1/cancel",
        json!({"key":"demo:CANCEL","reason":"fixture cancellation"}),
    );
    assert_eq!(
        keeper.get("/v1/blocked?fmt=json")["demo:BLOCK"],
        json!(["demo:CANCEL"])
    );
    assert!(!available(ready(&keeper), "demo:BLOCK"));
}

#[path = "native/migration.rs"]
mod migration;
#[path = "native/selected.rs"]
mod selected;
#[path = "native/unread_body.rs"]
mod unread_body;
