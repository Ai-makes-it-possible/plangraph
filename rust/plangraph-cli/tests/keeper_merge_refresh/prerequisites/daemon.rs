//! Isolated repository and authenticated daemon for Keeper prerequisite tests.
use super::keeper_postgres;
use pg_worker_core::test_process::{self, Child, Streams};
use postgres::{Client as Db, NoTls};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::TcpListener,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Output},
    time::{Duration, Instant},
};
use ureq::{http::Response, Agent, Body};

pub(super) struct Keeper {
    _daemon: Child,
    pub(super) admin: Db,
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
    pub(super) fn start(repo: &Path) -> Option<Self> {
        Self::start_at(repo, "refs/heads/main")
    }

    /// Start with a configured ref that may point to an annotated tag.
    pub(super) fn start_at(repo: &Path, reference: &str) -> Option<Self> {
        let postgres = keeper_postgres::command()?;
        let envs = postgres.get_envs().collect::<Vec<_>>();
        let dsn = envs
            .iter()
            .find_map(|(key, value)| (*key == "PG_DSN").then_some(*value).flatten())
            .unwrap();
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let schema = format!("spec_prereq_{:016x}", u64::from_ne_bytes(random));
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("keeper.json");
        keeper_config(&config, repo, &schema, reference, 0);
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
        let token = mint(admin_cli(&["init", "--router", "fixture-router"]));
        let restricted = mint(admin_cli(&[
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
            .arg(&config)
            .arg("--cursor-state")
            .arg(dir.path().join("cursors.json"))
            .arg("--python")
            .arg(postgres.get_program());
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        keeper_config(&config, repo, &schema, reference, port);
        drop(listener);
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
        wait_for_keeper(
            &mut keeper._daemon,
            &keeper.client,
            &keeper.base,
            &keeper.token,
        );
        Some(keeper)
    }

    /// Make an authenticated request and retain the actual HTTP status and body.
    pub(super) fn call(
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
    pub(super) fn json(&self, path: &str, body: Option<Value>) -> Value {
        let mut response = self.call(path, body.as_ref(), None, false);
        let status = response.status();
        let body: Value = response.body_mut().read_json().unwrap();
        assert!(status.is_success(), "{path}: {status} {body}");
        body
    }

    /// Assert the public Keeper status and substantive refusal message together.
    pub(super) fn refusal(
        &self,
        path: &str,
        body: Value,
        restricted: bool,
        status: u16,
        reason: &str,
    ) {
        let mut reply = self.call(path, Some(&body), None, restricted);
        let actual = reply.status().as_u16();
        let body: Value = reply.body_mut().read_json().unwrap();
        assert_eq!(actual, status, "{path}: {body}");
        assert!(
            body["msg"].as_str().is_some_and(|msg| msg.contains(reason)),
            "{path}: {body}"
        );
    }

    /// Observe the committed graph without any output filtering.
    pub(super) fn snapshot(&self) -> Value {
        self.json("snapshot?fmt=json", None)
    }

    /// Run the native definition CLI preview with the fixture credential.
    pub(super) fn preview(&self, row: Value) {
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

/// Write the daemon config with the mode required by the production loader.
fn keeper_config(config: &Path, repo: &Path, schema: &str, reference: &str, port: u16) {
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(config)
        .unwrap();
    serde_json::to_writer(
        file,
        &json!({
            "pg_schema": schema, "bind": format!("127.0.0.1:{port}"),
            "repos": {"demo": {"path": repo, "ref": reference}}, "merge_scan": []
        }),
    )
    .unwrap();
}

/// Wait for the native callback to appear on the authenticated ready route.
fn wait_for_keeper(
    daemon: &mut pg_worker_core::test_process::Child,
    client: &ureq::Agent,
    base: &str,
    token: &str,
) {
    use pg_worker_core::test_process;
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        test_process::checkpoint(deadline).expect("native Keeper did not become ready");
        assert!(!daemon.exited().unwrap(), "native Keeper exited at startup");
        if let Ok(mut reply) = client
            .get(format!("{}/v1/ready?fmt=json", base))
            .header("Authorization", format!("Bearer {}", token))
            .call()
        {
            if reply.status().is_success()
                && reply
                    .body_mut()
                    .read_json::<Value>()
                    .is_ok_and(|body| body.get("spec_blocked").is_some())
            {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
/// Extract the one-time test credential without putting it in assertion output.
fn mint(output: Output) -> String {
    assert!(
        output.status.success(),
        "admin setup failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| {
            line.split_once("token (shown once): ")
                .map(|(_, token)| token.to_owned())
        })
        .expect("fixture token missing")
}
/// Build an ordinary Keepable lane definition.
pub fn lane(id: &str) -> Value {
    json!({"project":"demo","id":id,"title":"Test work","description":"Define a fixture lane.",
        "done_criteria":"The fixture records its result.","review_tier":"standard","owner":"fixture-router"})
}

/// Find one committed definition in a full snapshot.
pub fn row<'a>(snapshot: &'a Value, key: &str) -> &'a Value {
    snapshot["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == key)
        .unwrap()
}
