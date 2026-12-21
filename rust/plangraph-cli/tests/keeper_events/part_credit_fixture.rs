//! A disposable PostgreSQL schema and the installed Keeper daemon.
use pg_worker_core::{git_test_support, run::record_io::atomic_write_private, test_postgres};
use postgres::{Client, NoTls};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub(super) struct Keeper {
    pub root: tempfile::TempDir,
    pub db: Client,
    pub schema: String,
    pub head: String,
    pub dispatcher: String,
    pub router: String,
    pub address: SocketAddr,
    daemon: Option<Child>,
}

impl Keeper {
    /// Prepare the existing Keeper schema and start the installed native ready hook.
    pub(super) fn start() -> Option<Self> {
        let Some(dsn) = test_postgres::authorized_dsn() else {
            eprintln!("SKIP part reconciliation fixture: PLANGRAPH_TEST_PG_DSN is unavailable");
            return None;
        };
        let root = tempfile::tempdir().unwrap();
        let mut nonce = [0u8; 8];
        getrandom::fill(&mut nonce).unwrap();
        let schema = format!("part_credit_{}", u64::from_le_bytes(nonce));
        let repo = root.path().join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main", "-q"]);
        fs::write(repo.join("sample.rs"), "fn fixture() {}\n").unwrap();
        git(&repo, &["add", "sample.rs"]);
        git(
            &repo,
            &[
                "commit",
                "-qm",
                "Fixture review\n\nPlan-Item: demo:REVIEW\nWriter: gpt-5",
            ],
        );
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let config = root.path().join("keeper.json");
        let proof_root = root.path().join("proof");
        pg_worker_core::run::record_io::create_private_dir(&proof_root).unwrap();
        atomic_write_private(&config, json!({
            "pg_schema":schema,"db":"keeper.db","snapshot":"snapshot.json","bind":address.to_string(),
            "repos":{"demo":{"path":repo,"ref":"main"}},
            "part_review_reconciliation":{"dispatcher":"credit-dispatcher","proof_root":proof_root}
        }).to_string().as_bytes()).unwrap();
        let db = Client::connect(&dsn, NoTls).expect("connect to disposable Keeper database");
        let mut fixture = Self {
            root,
            db,
            schema,
            head,
            dispatcher: String::new(),
            router: String::new(),
            address,
            daemon: None,
        };
        fixture.router = token(&admin(
            &dsn,
            &config,
            &["init", "--router", "fixture-router"],
        ));
        fixture.dispatcher = token(&admin(
            &dsn,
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
        fixture
            .db
            .execute(
                "INSERT INTO items (key, project, id, kind, state, epoch, round, claimed_by)
             VALUES ('demo:REVIEW','demo','REVIEW','lane','in_review',2,3,'fixture-writer')",
                &[],
            )
            .unwrap();
        let reference = json!({"commit":fixture.head}).to_string();
        fixture
            .db
            .execute(
                "INSERT INTO evidence (key,epoch,kind,ref,verified,at)
             VALUES ('demo:REVIEW',2,'commit+ci',$1,1,'2026-01-01T00:00:00Z')",
                &[&reference],
            )
            .unwrap();
        drop(socket);
        fixture.daemon = Some(start_daemon(fixture.root.path(), &dsn, &config));
        let deadline = Instant::now() + Duration::from_secs(20);
        let ready = fixture.root.path().join("keeper.log");
        loop {
            let daemon = fixture.daemon.as_mut().unwrap();
            assert!(
                daemon.try_wait().unwrap().is_none(),
                "Keeper exited before the native route registered"
            );
            if fs::read_to_string(&ready)
                .is_ok_and(|log| log.contains("keeper: native merge refresh installed"))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Keeper never reported its native ready hook"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
        Some(fixture)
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

    /// Deliver the immutable generation using the installed outbox and fixture credentials.
    pub(super) fn deliver(&self, request: &Value) -> Value {
        let key = "f".repeat(64);
        let bundle = self.root.path().join(&key);
        fs::create_dir(&bundle).unwrap();
        let full = json!({"version":1,"key":key,"requests":[request]}).to_string();
        let compact = json!({"version":1,"key":key,"locator":"full.json",
            "digest":format!("{:x}", Sha256::digest(full.as_bytes()))});
        fs::write(bundle.join("full.json"), full).unwrap();
        fs::write(bundle.join("compact.json"), compact.to_string()).unwrap();
        fs::write(bundle.join("requests.json"), json!([request]).to_string()).unwrap();
        let credentials = self.root.path().join("dispatcher.token");
        atomic_write_private(&credentials, self.dispatcher.as_bytes()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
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
            .unwrap();
        assert!(
            output.status.success(),
            "part credit delivery failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()[0]["reply"].clone()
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
fn admin(dsn: &str, config: &Path, args: &[&str]) -> String {
    let mut command = super::super::test_python::command();
    test_postgres::sanitize(&mut command);
    let output = command
        .env("PG_DSN", dsn)
        .env("PG_CONFIG", config)
        .args(["-m", "plangraph.keeper.cli", "admin"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "Keeper fixture admin failed");
    String::from_utf8(output.stdout).unwrap()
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
fn start_daemon(root: &Path, dsn: &str, config: &Path) -> Child {
    let runtime = super::super::test_python::command();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    test_postgres::sanitize(&mut command);
    for (key, value) in runtime.get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
    let log = File::create(root.join("keeper.log")).unwrap();
    command
        .args(["keeper-policy", "serve-merge-refresh", "--config"])
        .arg(config)
        .arg("--cursor-state")
        .arg(root.join("cursor.json"))
        .arg("--python")
        .arg(runtime.get_program())
        .env("PG_DSN", dsn)
        .env("PLANGRAPH_ENV_FILE", root.join("no-env"))
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap()
}

/// Run Git inside the fixture repository with its isolated identity.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "fixture Git command failed");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
