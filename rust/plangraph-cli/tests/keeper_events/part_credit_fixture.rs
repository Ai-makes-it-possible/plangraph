//! A disposable PostgreSQL schema and the installed Keeper daemon.
use pg_worker_core::{git_test_support, run::record_io::atomic_write_private};
use postgres::{Client, NoTls};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

#[path = "part_credit_fixture_generation.rs"]
mod generation;

pub(super) struct Keeper {
    pub root: tempfile::TempDir,
    pub db: Client,
    pub schema: String,
    pub head: String,
    pub(super) base: String,
    pub dispatcher: String,
    pub router: String,
    pub address: SocketAddr,
    daemon: Option<Child>,
    _runtime: super::super::keeper_postgres::KeeperCommand,
}

impl Keeper {
    /// Prepare the existing Keeper schema and start the installed native ready hook.
    pub(super) fn start() -> Self {
        Self::start_with_range(false)
    }

    /// Provision two disjoint commit owners for an actual split-review route.
    pub(super) fn start_routed() -> Self {
        Self::start_with_range(true)
    }

    /// Prepare the schema and fixture range before binding the service.
    fn start_with_range(routed: bool) -> Self {
        let runtime = super::super::keeper_postgres::runtime()
            .expect("part reconciliation acceptance requires PostgreSQL and psycopg");
        let dsn = runtime
            .get_envs()
            .find(|(name, _)| *name == "PG_DSN")
            .and_then(|(_, value)| value)
            .and_then(std::ffi::OsStr::to_str)
            .expect("PostgreSQL fixture DSN")
            .to_owned();
        let root = tempfile::tempdir().unwrap();
        let mut nonce = [0u8; 8];
        getrandom::fill(&mut nonce).unwrap();
        let schema = format!("part_credit_{}", u64::from_le_bytes(nonce));
        let repo = root.path().join("repo");
        let base = fixture_base(&repo, routed);
        git(&repo, &["checkout", "-qb", "review"]);

        if routed {
            for (directory, key) in [("negative", "REVIEW"), ("positive", "PASS")] {
                fs::create_dir(repo.join(directory)).unwrap();
                fs::write(repo.join(directory).join("sample.rs"), "fn fixture() {}\n").unwrap();
                git(&repo, &["add", directory]);
                git(
                    &repo,
                    &[
                        "commit",
                        "-qm",
                        &format!("Review fixture\n\nPlan-Item: demo:{key}\nWriter: gpt-5"),
                    ],
                );
            }
        } else {
            fs::write(repo.join("sample.rs"), "fn fixture() {}\n").unwrap();
            git(&repo, &["add", "sample.rs"]);
            git(
                &repo,
                &[
                    "commit",
                    "-qm",
                    "Fixture review\n\nPlan-Item: demo:REVIEW\nPlan-Item: demo:PASS\nWriter: gpt-5",
                ],
            );
        }
        let head = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-q", "main"]);
        git(
            &repo,
            &["merge", "--no-ff", "-qm", "fixture landing", "review"],
        );
        let bin = root.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let checks = json!({"total_count":1,"check_runs":[{"name":"fixture","head_sha":head,
            "status":"completed","conclusion":"success"}]});
        pg_worker_core::executable_test_support::write_private_executable(
            bin.join("gh"),
            format!(
                r#"#!/bin/sh
case "$2" in */check-runs*) printf '%s' '{checks}';; *) printf '%s' '[]';; esac
"#
            ),
        );
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let config = root.path().join("keeper.json");
        let proof_root = root.path().join("proof");
        pg_worker_core::run::record_io::create_private_dir(&proof_root).unwrap();
        atomic_write_private(&config, json!({
            "pg_schema":schema,"db":"keeper.db","snapshot":"snapshot.json","bind":address.to_string(),
            "repos":{"demo":{"path":repo,"ref":"main","non_pr":true}},"ci":{"demo":"fixture/repo"},
            "part_review_reconciliation":{"dispatcher":"credit-dispatcher","proof_root":proof_root}
        }).to_string().as_bytes()).unwrap();
        let db = Client::connect(&dsn, NoTls).expect("connect to disposable Keeper database");
        let mut fixture = Self {
            root,
            db,
            schema,
            head,
            base,
            dispatcher: String::new(),
            router: String::new(),
            address,
            daemon: None,
            _runtime: runtime,
        };
        fixture.router = token(&admin(
            &fixture._runtime,
            &config,
            &["init", "--router", "fixture-router"],
        ));
        fixture.dispatcher = token(&admin(
            &fixture._runtime,
            &config,
            &[
                "add-principal",
                "credit-dispatcher",
                "--role",
                "spawner",
                "--projects",
                "demo",
            ],
        ));
        fixture
            .db
            .batch_execute(&format!("SET search_path TO {}", fixture.schema))
            .unwrap();
        for id in ["REVIEW", "PASS"] {
            let key = format!("demo:{id}");
            fixture.db.execute(
                "INSERT INTO items (key, project, id, kind, state, epoch, round, claimed_by, note, owner_family)
                 VALUES ($1,'demo',$2,'lane','in_review',2,3,'fixture-writer','no deploy needed: fixture','openai')",
                &[&key, &id],
            ).unwrap();
            let reference = json!({"commit":fixture.head}).to_string();
            fixture
                .db
                .execute(
                    "INSERT INTO evidence (key,epoch,kind,ref,verified,at)
                 VALUES ($1,2,'commit+ci',$2,1,'2026-01-01T00:00:00Z')",
                    &[&key, &reference],
                )
                .unwrap();
        }
        fixture.daemon = Some(start_daemon(
            fixture.root.path(),
            &fixture._runtime,
            &config,
        ));
        let deadline = Instant::now() + Duration::from_secs(20);
        let ready = fixture.root.path().join("ready.json");
        loop {
            let daemon = fixture.daemon.as_mut().unwrap();
            assert!(
                daemon.try_wait().unwrap().is_none(),
                "Keeper exited before the native route registered"
            );
            if let Ok(bytes) = fs::read(&ready) {
                let ready: Value = serde_json::from_slice(&bytes).unwrap();
                fixture
                    .address
                    .set_port(ready["port"].as_u64().unwrap().try_into().unwrap());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Keeper never reported its native ready hook"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
        fixture
    }

    /// Write test-specific protected proof independently of the HTTP dispatcher.
    pub(super) fn protect(&self, request: &Value) -> PathBuf {
        let path = self.root.path().join("proof").join(format!(
            "{}-{}.json",
            request["roster_digest"].as_str().unwrap(),
            request["membership_digest"].as_str().unwrap()
        ));
        atomic_write_private(&path, json!([request]).to_string().as_bytes()).unwrap();
        path
    }

    /// Use a fresh authenticated HTTP client for requests and independent read-back.
    pub(super) fn post(&self, verb: &str, token: &str, value: &Value) -> (u16, Value) {
        post(self.address, verb, token, value)
    }

    /// Send a valid request and read one header byte after the transaction commits.
    /// Closing this connection discards the acknowledgement at the client.
    pub(super) fn lose_acknowledgement(&self, request: &Value) {
        let body = request.to_string();
        let mut stream = TcpStream::connect_timeout(&self.address, Duration::from_secs(5)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        write!(stream, "POST /v1/part_review_reconcile HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.address, self.dispatcher, body.len()).unwrap();
        stream.read_exact(&mut [0]).unwrap();
    }

    /// Deliver through a fresh installed outbox invocation, including settled replay.
    pub(super) fn deliver(&self, bundle: &Path) -> Value {
        let output = self.deliver_output(bundle);
        assert!(
            output.status.success(),
            "part credit delivery failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()[0].clone()
    }

    /// Collect the installed outbox reply, including validation refusals.
    pub(super) fn deliver_output(&self, bundle: &Path) -> Output {
        let credentials = self.root.path().join("dispatcher.token");
        atomic_write_private(&credentials, self.dispatcher.as_bytes()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args([
                "keeper-outbox",
                "part-credit",
                &format!("http://{}", self.address),
            ])
            .arg(bundle)
            .env("PG_TOKEN_FILE", credentials)
            .env("PG_OUTBOX", self.root.path().join("outbox.jsonl"))
            .env("PLANGRAPH_ENV_FILE", self.root.path().join("no-env"))
            .output()
            .unwrap()
    }
}

pub(super) fn post(address: SocketAddr, verb: &str, token: &str, value: &Value) -> (u16, Value) {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(4)))
        .build();
    let mut response = ureq::Agent::new_with_config(config)
        .post(format!("http://{address}/v1/{verb}"))
        .header("Authorization", format!("Bearer {token}"))
        .send_json(value)
        .unwrap();
    (
        response.status().as_u16(),
        response.body_mut().read_json().unwrap(),
    )
}

impl Drop for Keeper {
    /// Stop the fixture process and remove only the isolated fixture schema.
    fn drop(&mut self) {
        if let Some(child) = self.daemon.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = self
            .db
            .batch_execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema));
    }
}

/// Use the existing admin command to provision the fixture's keys and schema.
fn admin(
    runtime: &super::super::keeper_postgres::KeeperCommand,
    config: &Path,
    args: &[&str],
) -> String {
    let mut command = Command::new(runtime.get_program());
    copy_runtime(runtime, &mut command);
    let output = command
        .env("PG_CONFIG", config)
        .args(["-m", "plangraph.keeper.cli", "admin"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "Keeper fixture admin failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Carry the fixture interpreter and only its prepared environment to the native daemon.
pub(super) fn copy_runtime(runtime: &Command, command: &mut Command) {
    for (key, value) in runtime.get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
}

/// Retrieve a fixture token from the admin protocol without logging it.
fn token(output: &str) -> String {
    output
        .lines()
        .last()
        .unwrap()
        .split_once("token (shown once): ")
        .unwrap()
        .1
        .to_owned()
}

/// Use the production native service entry point with the checkout's runtime.
fn start_daemon(
    root: &Path,
    runtime: &super::super::keeper_postgres::KeeperCommand,
    config: &Path,
) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    copy_runtime(runtime, &mut command);
    let path = runtime
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .and_then(|(_, path)| path)
        .unwrap();
    command.env(
        "PATH",
        std::env::join_paths(std::iter::once(root.join("bin")).chain(std::env::split_paths(path)))
            .unwrap(),
    );
    let log = File::create(root.join("keeper.log")).unwrap();
    command
        .args(["keeper-policy", "serve-merge-refresh", "--config"])
        .arg(config)
        .arg("--cursor-state")
        .arg(root.join("cursor.json"))
        .arg("--python")
        .arg(runtime.get_program())
        .arg("--ready-file")
        .arg(root.join("ready.json"))
        .env("PLANGRAPH_ENV_FILE", root.join("no-env"))
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap()
}

/// Initialize the common base used by the Keeper fixture and its detached worktree.
pub(super) fn fixture_base(repo: &Path, routed: bool) -> String {
    fs::create_dir(repo).unwrap();
    git(repo, &["init", "-b", "main", "-q"]);
    if routed {
        fs::write(
            repo.join(".gitignore"),
            include_str!("../../../../.gitignore"),
        )
        .unwrap();
        git(repo, &["add", ".gitignore"]);
    }
    git(repo, &["commit", "--allow-empty", "-qm", "fixture base"]);
    git(repo, &["rev-parse", "HEAD"])
}

/// Run Git inside the fixture repository with its isolated identity.
pub(super) fn git(repo: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "fixture Git command failed");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
