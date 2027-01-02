//! Isolated repository and authenticated daemon for Keeper prerequisite tests.
use crate::keeper_postgres;
use crate::test_python::copy_command_env;
use pg_worker_core::test_process::{self, Child, Streams};
#[path = "startup.rs"]
mod startup;
use postgres::{Client as Db, NoTls};
use serde_json::{json, Value};
pub(super) use startup::Setup;
use startup::{keeper_config, mint, start_daemon};
use std::{
    io::Write,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use ureq::{http::Response, Agent, Body};

pub(super) struct Keeper {
    _daemon: Child,
    pub(super) admin: Db,
    schema: String,
    postgres: keeper_postgres::KeeperCommand,
    dir: tempfile::TempDir,
    base: String,
    token: String,
    restricted: String,
    holder: String,
    client: Agent,
}

impl Keeper {
    /// Start a production-shaped daemon against a disposable Keeper schema.
    pub(super) fn start(repo: &Path) -> Option<Self> {
        Self::start_at(repo, "refs/heads/main")
    }

    /// Start with a configured ref that may point to an annotated tag.
    pub(super) fn start_at(repo: &Path, reference: &str) -> Option<Self> {
        Self::start_with(repo, reference, &Setup::default())
    }

    /// Start with extra settings, a command prefix on PATH, or without the native hooks.
    pub(super) fn start_with(repo: &Path, reference: &str, setup: &Setup) -> Option<Self> {
        Self::start_prepared(repo, reference, setup, |_| {})
    }

    /// Seed a versioned projection after Keeper init and before the HTTP daemon starts.
    pub(super) fn start_prepared(
        repo: &Path,
        reference: &str,
        setup: &Setup,
        prepare: impl FnOnce(&mut Db),
    ) -> Option<Self> {
        Self::try_start_prepared(repo, reference, setup, prepare)
            .map(|result| result.unwrap_or_else(|err| panic!("native Keeper start failed: {err}")))
    }

    /// Retain a startup refusal so tests can assert that the daemon never became ready.
    pub(super) fn try_start_prepared(
        repo: &Path,
        reference: &str,
        setup: &Setup,
        prepare: impl FnOnce(&mut Db),
    ) -> Option<std::io::Result<Self>> {
        let postgres = keeper_postgres::command()?;
        let dsn = postgres
            .get_envs()
            .find_map(|(key, value)| (key == "PG_DSN").then_some(value).flatten())
            .unwrap();
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let schema = format!("spec_prereq_{:016x}", u64::from_ne_bytes(random));
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("keeper.json");
        keeper_config(&config, repo, &schema, reference, 0, &setup.extra);
        let admin_cli = |args: &[&str]| admin_cli(&postgres, &config, args);
        let token = mint(admin_cli(&["init", "--router", "fixture-router"]));
        let restricted = mint(admin_cli(&[
            "add-principal",
            "fixture-foreign",
            "--role",
            "l1",
            "--projects",
            "other",
        ]));
        let holder = mint(admin_cli(&[
            "add-principal",
            "fixture-holder",
            "--role",
            "l1",
            "--projects",
            "demo",
        ]));
        let mut admin = Db::connect(dsn.to_str().unwrap(), NoTls).unwrap();
        admin
            .batch_execute(&format!("SET search_path TO {schema}"))
            .unwrap();
        struct Preparing<'a>(&'a mut Db, &'a str);
        impl Drop for Preparing<'_> {
            /// Remove the fixture schema when its preparation panics.
            fn drop(&mut self) {
                if std::thread::panicking() {
                    let _ = self
                        .0
                        .batch_execute(&format!("DROP SCHEMA {} CASCADE", self.1));
                }
            }
        }
        let preparing = Preparing(&mut admin, &schema);
        prepare(&mut *preparing.0);
        drop(preparing);
        let ready = (!setup.plain).then(|| dir.path().join("ready.json"));
        let mut daemon = if setup.plain {
            let mut daemon = Command::new(postgres.get_program());
            daemon.args(["-m", "plangraph.keeper.daemon", "--config"]);
            daemon.arg(&config);
            daemon
        } else {
            let mut daemon = Command::new(env!("CARGO_BIN_EXE_plangraph"));
            daemon.args(["keeper-policy", "serve-merge-refresh", "--config"]);
            daemon.arg(&config).arg("--cursor-state");
            daemon
                .arg(dir.path().join("cursors.json"))
                .arg("--python")
                .arg(postgres.get_program())
                .arg("--ready-file")
                .arg(dir.path().join("ready.json"));
            daemon
        };
        copy_command_env(&postgres, &mut daemon);
        daemon.env("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"));
        daemon.env("PLANGRAPH_ENV_FILE", dir.path().join("fixture.env"));
        if let Some(first) = &setup.path {
            let inherited = postgres
                .get_envs()
                .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
                .unwrap();
            let rest = std::env::split_paths(inherited);
            let path = std::iter::once(first.clone()).chain(rest);
            daemon.env("PATH", std::env::join_paths(path).unwrap());
        }
        let client: Agent = Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        let configure = |port| keeper_config(&config, repo, &schema, reference, port, &setup.extra);
        let (daemon, base) =
            match start_daemon(&daemon, configure, &client, &token, ready.as_deref()) {
                Ok(started) => started,
                Err(err) => {
                    let _ = admin.batch_execute(&format!("DROP SCHEMA {schema} CASCADE"));
                    return Some(Err(err));
                }
            };
        Some(Ok(Self {
            _daemon: daemon,
            admin,
            schema,
            postgres,
            dir,
            base,
            token,
            restricted,
            holder,
            client,
        }))
    }

    /// The router's requests as an owned closure, for a second thread.
    #[allow(dead_code)] // Only the decision-read tests send from a second thread.
    pub(super) fn poster(&self) -> impl Fn(&str, Value) -> (u16, Value) + Send + 'static {
        let (client, base) = (self.client.clone(), self.base.clone());
        let auth = format!("Bearer {}", self.token);
        move |path, body| {
            let mut reply = client
                .post(format!("{base}/v1/{path}"))
                .header("Authorization", &auth)
                .send_json(body)
                .unwrap();
            (
                reply.status().as_u16(),
                reply.body_mut().read_json().unwrap(),
            )
        }
    }

    /// The daemon's address and the router's authorization, for a hand-written request.
    #[allow(dead_code)] // Only the decision-read tests write their own requests.
    pub(super) fn endpoint(&self) -> (String, String) {
        let address = self.base.trim_start_matches("http://").to_owned();
        (address, format!("Bearer {}", self.token))
    }

    /// Send one write as the lane-holding principal.
    #[allow(dead_code)] // Only the decision-read tests claim as the holder.
    pub(super) fn post_as_holder(&self, path: &str, body: Value) -> (u16, Value) {
        let mut reply = self.call_as(path, Some(&body), None, &self.holder);
        (
            reply.status().as_u16(),
            reply.body_mut().read_json().unwrap(),
        )
    }

    /// Mint another fixture credential through Keeper auth.
    #[allow(dead_code)] // Only the decision-row tests add principals after startup.
    pub(super) fn add_principal(&self, name: &str, role: &str, projects: &str) -> String {
        mint(admin_cli(
            &self.postgres,
            &self.dir.path().join("keeper.json"),
            &[
                "add-principal",
                name,
                "--role",
                role,
                "--projects",
                projects,
            ],
        ))
    }

    /// Make an authenticated request and retain the actual HTTP status and body.
    pub(super) fn call(
        &self,
        path: &str,
        body: Option<&Value>,
        receipt: Option<&str>,
        restricted: bool,
    ) -> Response<Body> {
        let token = if restricted {
            &self.restricted
        } else {
            &self.token
        };
        self.call_as(path, body, receipt, token)
    }

    /// Edit dependencies using the scoped non-router lease holder.
    pub(super) fn edit_as_holder(&self, key: &str, deps: Value) -> Response<Body> {
        let body = json!({"key":key,"fields":{"depends_on":deps}});
        self.call_as("edit_definition", Some(&body), None, &self.holder)
    }

    /// Send an authenticated fixture request with the selected credential.
    pub(super) fn call_as(
        &self,
        path: &str,
        body: Option<&Value>,
        receipt: Option<&str>,
        token: &str,
    ) -> Response<Body> {
        let url = format!("{}/v1/{path}", self.base);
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

    /// Preview the definition batch with the same graph the test will submit.
    pub(super) fn preview(&self, items: &[Value]) {
        let mut definition = tempfile::NamedTempFile::new_in(self.dir.path()).unwrap();
        serde_json::to_writer(&mut definition, &json!({"items":items})).unwrap();
        let mut token = tempfile::NamedTempFile::new_in(self.dir.path()).unwrap();
        writeln!(token, "{}", self.token).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        copy_command_env(&self.postgres, &mut command);
        let out = command
            .env("PLANGRAPH_ENV_FILE", self.dir.path().join("fixture.env"))
            .env("PG_URL", &self.base)
            .env("PG_TOKEN_FILE", token.path())
            .env("NO_PROXY", "*")
            .args(["keeper", "define", "--check", "--file"])
            .arg(definition.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Run Keeper administration against this fixture's configuration and database.
fn admin_cli(
    postgres: &keeper_postgres::KeeperCommand,
    config: &Path,
    args: &[&str],
) -> std::process::Output {
    let mut command = Command::new(postgres.get_program());
    copy_command_env(postgres, &mut command);
    command
        .args(["-m", "plangraph.keeper.cli", "--config"])
        .arg(config)
        .arg("admin")
        .args(args);
    test_process::execute(
        &command,
        Instant::now() + Duration::from_secs(30),
        Streams::Capture,
    )
    .unwrap()
}

/// Ensure child construction retains both fixture exports and sanitization.
#[test]
fn copied_fixture_environment_preserves_removals() {
    let mut fixture = Command::new("fixture");
    fixture.env("PG_KEEPER_BACKEND", "postgres");
    fixture.env_remove("PYTHONHOME");
    let mut command = Command::new("child");
    command.env("PYTHONHOME", "overridden");
    copy_command_env(&fixture, &mut command);
    let entries: Vec<_> = command.get_envs().collect();
    assert!(entries.contains(&("PG_KEEPER_BACKEND".as_ref(), Some("postgres".as_ref()))));
    assert!(entries.contains(&("PYTHONHOME".as_ref(), None)));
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

/// Build an ordinary Keepable lane definition.
pub fn lane(id: &str) -> Value {
    json!({
        "project": "demo",
        "id": id,
        "title": "Test work",
        "description": concat!(
            "Why: The prerequisite tests need work items with controlled dependencies.\n",
            "How: Define this lane in the fixture graph and observe Keeper's dependency and readiness decisions."
        ),
        "done_criteria": "The fixture records its result.",
        "review_tier": "standard",
        "owner": "fixture-router"
    })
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

impl Keeper {
    /// The private, synthetic configuration used only by this test daemon.
    #[allow(dead_code)]
    pub(super) fn oversight_fixture_config(&self) -> std::path::PathBuf {
        self.dir.path().join("keeper.json")
    }

    /// Prepare the real oversight CLI with this disposable fixture's config.
    #[allow(dead_code)] // Shared by the prerequisites and decision ledger tests.
    pub(super) fn oversight_fixture_command(&self, decision: &str, output: &Path) -> Command {
        let mut command = Command::new(self.postgres.get_program());
        copy_command_env(&self.postgres, &mut command);
        let inherited = self
            .postgres
            .get_envs()
            .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
            .unwrap();
        let bin = Path::new(env!("CARGO_BIN_EXE_plangraph")).parent().unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin.to_owned()).chain(std::env::split_paths(inherited)),
        )
        .unwrap();
        command
            .env("PATH", path)
            .env("HOME", self.dir.path())
            .env("PG_OVERSIGHT_LIVE", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PG_DATA_DIR", self.dir.path().join("unusable"))
            .env(
                "PLANGRAPH_SITE_CONFIG",
                self.dir.path().join("unusable-site.toml"),
            )
            .env_remove("PG_URL")
            .env_remove("PG_TOKEN_FILE")
            .args(["-m", "plangraph.keeper.cli", "--config"])
            .arg(self.dir.path().join("keeper.json"))
            .args([
                "admin",
                "mint-oversight-token",
                "fixture-oversight",
                "--go",
                decision,
                "--token-out",
            ])
            .arg(output);
        command
    }

    #[allow(dead_code)]
    pub(super) fn mint_oversight_fixture(
        &self,
        decision: &str,
        output: &Path,
    ) -> std::process::Output {
        test_process::execute(
            &self.oversight_fixture_command(decision, output),
            Instant::now() + Duration::from_secs(60),
            Streams::Capture,
        )
        .unwrap()
    }
}
