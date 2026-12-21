//! Exercise spec prerequisites through the native daemon and regular authenticated routes.
#[path = "prerequisites/fixture.rs"]
mod fixture;
#[path = "../../../test_support/keeper_postgres.rs"]
mod keeper_postgres;

use fixture::{git, govern, lane, repo, row, scaffold};
use pg_worker_core::test_process::{self, Child, Streams};
use postgres::{Client as Db, NoTls};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::TcpListener,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use ureq::{http::Response, Agent, Body};

struct Keeper {
    _daemon: Child,
    admin: Db,
    schema: String,
    _postgres: keeper_postgres::KeeperCommand,
    dir: tempfile::TempDir,
    base: String,
    token: String,
    restricted: String,
    client: Agent,
}

impl Keeper {
    /// Start a production-shaped daemon against a disposable Keeper schema.
    fn start(repo: &Path) -> Option<Self> {
        let postgres = keeper_postgres::command()?;
        let envs = postgres.get_envs().collect::<Vec<_>>();
        let dsn = envs
            .iter()
            .find_map(|(key, value)| (*key == "PG_DSN").then_some(*value).flatten())
            .unwrap();
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let schema = format!("spec_prereq_{:016x}", u64::from_ne_bytes(random));
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("keeper.json");
        fixture::keeper_config(&config, repo, &schema, port);
        let admin_cli = |args: &[&str]| {
            let mut command = Command::new(postgres.get_program());
            command
                .envs(
                    envs.iter()
                        .filter_map(|(key, value)| value.map(|v| (key, v))),
                )
                .args(["-m", "plangraph.keeper.cli", "--config"])
                .arg(&config)
                .arg("admin")
                .args(args);
            test_process::execute(
                &command,
                Instant::now() + Duration::from_secs(30),
                Streams::Capture,
            )
            .unwrap()
        };
        let token = fixture::mint(admin_cli(&["init", "--router", "fixture-router"]));
        let restricted = fixture::mint(admin_cli(&[
            "add-principal",
            "fixture-foreign",
            "--role",
            "l1",
            "--projects",
            "other",
        ]));
        let mut admin = Db::connect(dsn.to_str().unwrap(), NoTls).unwrap();
        admin
            .batch_execute(&format!("SET search_path TO {schema}"))
            .unwrap();
        let mut daemon = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        daemon
            .envs(
                envs.iter()
                    .filter_map(|(key, value)| value.map(|v| (key, v))),
            )
            .env("PLANGRAPH_ENV_FILE", dir.path().join("fixture.env"))
            .args(["keeper-policy", "serve-merge-refresh", "--config"])
            .arg(config)
            .arg("--cursor-state")
            .arg(dir.path().join("cursors.json"))
            .arg("--python")
            .arg(postgres.get_program());
        let daemon = test_process::start(&daemon, Streams::Live).unwrap();
        let mut keeper = Self {
            _daemon: daemon,
            admin,
            schema,
            _postgres: postgres,
            dir,
            base: format!("http://127.0.0.1:{port}"),
            token,
            restricted,
            client: Agent::config_builder()
                .proxy(None)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(10)))
                .build()
                .into(),
        };
        fixture::wait_for_keeper(
            &mut keeper._daemon,
            &keeper.client,
            &keeper.base,
            &keeper.token,
        );
        Some(keeper)
    }

    /// Make an authenticated request and retain the actual HTTP status and body.
    fn call(
        &self,
        path: &str,
        body: Option<&Value>,
        receipt: Option<&str>,
        restricted: bool,
    ) -> Response<Body> {
        let url = format!("{}/v1/{path}", self.base);
        let token = if restricted {
            &self.restricted
        } else {
            &self.token
        };
        let auth = format!("Bearer {token}");
        if let Some(body) = body {
            let request = self.client.post(&url).header("Authorization", &auth);
            let request = if let Some(key) = receipt {
                request.header("Idempotency-Key", key)
            } else {
                request
            };
            request.send_json(body).unwrap()
        } else {
            self.client
                .get(&url)
                .header("Authorization", &auth)
                .call()
                .unwrap()
        }
    }

    /// Decode an expected successful response.
    fn json(&self, path: &str, body: Option<Value>) -> Value {
        let mut response = self.call(path, body.as_ref(), None, false);
        let status = response.status();
        let body: Value = response.body_mut().read_json().unwrap();
        assert!(status.is_success(), "{path}: {status} {body}");
        body
    }

    /// Observe the committed graph without any output filtering.
    fn snapshot(&self) -> Value {
        self.json("snapshot?fmt=json", None)
    }

    /// Run the native definition CLI preview with the fixture credential.
    fn preview(&self, row: Value) {
        let definition = self.dir.path().join("definition.json");
        fs::write(&definition, json!({"items":[row]}).to_string()).unwrap();
        let token = self.dir.path().join("token");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&token)
            .unwrap();
        writeln!(file, "{}", self.token).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env("PLANGRAPH_ENV_FILE", self.dir.path().join("fixture.env"))
            .env("PG_URL", &self.base)
            .env("PG_TOKEN_FILE", token)
            .env("NO_PROXY", "*")
            .args(["keeper", "define", "--check", "--file"])
            .arg(definition)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

impl Drop for Keeper {
    /// Stop the daemon before removing the schema owned by this test.
    fn drop(&mut self) {
        let _ = self._daemon.stop();
        let _ = self
            .admin
            .batch_execute(&format!("DROP SCHEMA {} CASCADE", self.schema));
    }
}

/// Verify materialization, canonical aliasing, previews, retries and rollback using Keeper HTTP.
#[test]
fn definition_materializes_spec_edges() {
    let repo = repo();
    let root = repo.path();
    for (id, deps) in [
        ("WORK", vec!["demo:DEP", "other:OLD"]),
        ("BATCH", vec!["demo:NEW-DEP"]),
        ("SELF", vec!["other:SELF"]),
        ("CANCELLED", vec!["demo:STOPPED"]),
        ("SCOPED", vec!["other:ONLY"]),
    ] {
        scaffold(root, &format!("demo:{id}"));
        govern(root, id, &deps, &[], false);
    }
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "spec prerequisites"]);
    let Some(keeper) = Keeper::start(root) else {
        return;
    };
    let mut old = lane("OLD");
    old["project"] = json!("other");
    let mut old_self = lane("SELF");
    old_self["project"] = json!("other");
    let mut only = lane("ONLY");
    only["project"] = json!("other");
    keeper.json(
        "create_items",
        Some(json!({"items":[lane("DEP"),lane("MANUAL"),lane("STOPPED"),old,old_self,only]})),
    );
    keeper.json("apply_ops", Some(json!({"ops":[{"op":"rehome","key":"other:OLD","new_project":"demo"},{"op":"rehome","key":"other:SELF","new_project":"demo"}]})));
    keeper.json(
        "cancel",
        Some(json!({"key":"demo:STOPPED","reason":"Fixture cancellation"})),
    );
    let before = keeper.snapshot();
    let mut work = lane("WORK");
    work["depends_on"] = json!(["MANUAL"]);
    keeper.preview(work.clone());
    assert_eq!(keeper.snapshot()["head_seq"], before["head_seq"]);
    keeper.json("create_items", Some(json!({"items":[work]})));
    let request = json!({"key":"demo:WORK","n":4});
    let mut first = keeper.call(
        "set_priority",
        Some(&request),
        Some("definition-fixture-1"),
        false,
    );
    let mut replay = keeper.call(
        "set_priority",
        Some(&request),
        Some("definition-fixture-1"),
        false,
    );
    assert!(first.status().is_success() && replay.status().is_success());
    let first: Value = first.body_mut().read_json().unwrap();
    assert_eq!(first, replay.body_mut().read_json::<Value>().unwrap());
    let committed = keeper.snapshot();
    assert_eq!(
        row(&committed, "demo:WORK")["depends_on"],
        json!(["demo:DEP", "demo:MANUAL", "demo:OLD"])
    );
    let edit = json!({"key":"demo:WORK","fields":{"depends_on":{"remove":["other:OLD"]}}});
    assert!(!keeper
        .call("edit_definition", Some(&edit), None, true)
        .status()
        .is_success());
    let mut refusal = keeper.call("edit_definition", Some(&edit), None, false);
    assert!(!refusal.status().is_success());
    assert!(refusal
        .body_mut()
        .read_to_string()
        .unwrap()
        .contains("mandatory spec prerequisite demo:OLD"));
    let operations = json!({"ops":[{"op":"create","item":lane("NEW-DEP")},{"op":"create","item":lane("BATCH")},{"op":"remove_dep","key":"demo:WORK","dep":"demo:DEP"}]});
    assert!(!keeper
        .call("apply_ops", Some(&operations), None, false)
        .status()
        .is_success());
    assert_eq!(keeper.snapshot()["head_seq"], committed["head_seq"]);
    let ordered = json!({"ops":[{"op":"create","item":lane("NEW-DEP")},{"op":"create","item":lane("BATCH")}]});
    keeper.json("apply_ops", Some(ordered));
    assert_eq!(
        row(&keeper.snapshot(), "demo:BATCH")["depends_on"],
        json!(["demo:NEW-DEP"])
    );
    keeper.json(
        "grant_apply",
        Some(json!({"principal":"fixture-foreign","project":"demo"})),
    );
    let scoped = json!({"ops":[{"op":"create","item":lane("SCOPED")}]});
    let mut refusal = keeper.call("apply_ops", Some(&scoped), None, true);
    assert_eq!(refusal.status().as_u16(), 403);
    assert!(refusal
        .body_mut()
        .read_to_string()
        .unwrap()
        .contains("other:ONLY"));
    let cancelled = json!({"items":[lane("CANCELLED")]});
    assert!(!keeper
        .call("create_items", Some(&cancelled), None, false)
        .status()
        .is_success());
    let self_ref = json!({"key":"demo:SELF","fields":{"title":"Still a fixture"}});
    assert!(keeper
        .call("edit_definition", Some(&self_ref), None, false)
        .body_mut()
        .read_to_string()
        .unwrap()
        .contains("resolves to itself"));
}

/// Verify strict eligibility despite a train witness, and enforce the ready limit after gates.
#[test]
fn ready_excludes_open_spec_prerequisites() {
    let repo = repo();
    let root = repo.path();
    for (id, deps, questions, hold) in [
        ("HOLD", &[][..], &["Q1"][..], true),
        ("TRAIN", &["demo:DEP"][..], &[][..], false),
        ("MISSING", &["demo:DONE"][..], &[][..], false),
    ] {
        scaffold(root, &format!("demo:{id}"));
        govern(root, id, deps, questions, hold);
    }
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "spec prerequisites"]);
    let mut keeper = match Keeper::start(root) {
        Some(keeper) => keeper,
        None => return,
    };
    let mut hold = lane("HOLD");
    hold["priority"] = json!(10);
    let mut goes = lane("GOES");
    goes["priority"] = json!(3);
    let mut wrong = lane("INVALID");
    wrong["design_ref"] = json!("docs/specs/HOLD.md");
    let mut train = lane("TRAIN");
    train["depends_on"] = json!(["DEP"]);
    keeper.json(
        "import_items",
        Some(json!({"items":[hold,train,lane("MISSING"),wrong,goes,lane("DEP"),lane("DONE")]})),
    );
    keeper
        .admin
        .execute("UPDATE items SET state='done' WHERE key='demo:DONE'", &[])
        .unwrap();
    let base = git(root, &["rev-parse", "HEAD"]);
    let manifest = json!({"batch_key":"fixture","parts":[{"pr":5,"head":base,"review_runs":{"demo:DEP":["review-run"]}}]}).to_string();
    keeper
        .admin
        .execute(
            "INSERT INTO landing_trains (repo,pr,base,head,manifest) VALUES ('demo',5,$1,$1,$2)",
            &[&base, &manifest],
        )
        .unwrap();
    let ready = keeper.json("ready?fmt=json&project=demo&n=1&mine=1", None);
    assert_eq!(ready["items"][0]["key"], "demo:GOES");
    let blocked: Vec<_> = ready["spec_blocked"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        blocked,
        ["demo:HOLD", "demo:INVALID", "demo:MISSING", "demo:TRAIN"]
    );
    let text = keeper
        .call("ready?project=demo&n=1", None, None, false)
        .body_mut()
        .read_to_string()
        .unwrap();
    assert!(text.contains("Spec blocked demo:TRAIN: unmet_prerequisite demo:DEP open"));
    assert!(text.contains("Spec blocked demo:HOLD: open_question Q1"));
    govern(root, "HOLD", &[], &[], false);
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "authorized resolution"]);
    assert_eq!(
        keeper.json("ready?fmt=json&project=demo&n=1", None)["items"][0]["key"],
        "demo:HOLD"
    );
    git(root, &["update-ref", "-d", "refs/heads/main"]);
    let moved = keeper.json("ready?fmt=json&project=demo&all=1", None);
    assert!(!moved["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["key"] == "demo:HOLD"));
}
