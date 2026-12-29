//! The Keeper and owner service processes of the browser save test.
use super::keeper_postgres::{self, KeeperCommand};
use super::support::secret;
use serde_json::{json, Value};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "kept_proxy.rs"]
mod wire;
pub use wire::{relay, Proxy};

/// The service started by this test reads its configuration from here.
pub const CONFIG_ENV: &str = "OWNER_WEB_KEPT_CONFIG";

/// The compiled CLI, staged beside the test binary when it runs in the CI jail.
pub fn plangraph() -> Command {
    let path = std::env::var_os("OWNER_WEB_KEPT_CLI")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_plangraph").into());
    Command::new(path)
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "{what} did not happen");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn stop(child: &mut Option<Child>) {
    if let Some(mut child) = child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// `plangraph.keeper.daemon` with its database, which outlive each other's restarts.
pub struct Keeper {
    database: KeeperCommand,
    config: PathBuf,
    home: PathBuf,
    pub port: u16,
    daemon: Option<Child>,
    tokens: Vec<(String, String)>,
}

impl Keeper {
    pub fn new(root: &Path) -> Self {
        let database = keeper_postgres::runtime()
            .expect("this test needs PostgreSQL server tools and psycopg; see docs/owner-web.md");
        let dsn = database
            .get_envs()
            .find_map(|(name, value)| (name == "PG_DSN").then_some(value).flatten())
            .expect("the fixture names its database")
            .to_string_lossy()
            .into_owned();
        let port = free_port();
        let config = root.join("keeper.json");
        let settings = json!({"backend": "postgres", "dsn": dsn,
            "bind": format!("127.0.0.1:{port}"),
            "snapshot": root.join("plan.snapshot.json")});
        secret(&config, &settings.to_string());
        let mut keeper = Self {
            database,
            config,
            home: root.to_owned(),
            port,
            daemon: None,
            tokens: Vec::new(),
        };
        keeper.admin(&["init"]);
        for (name, role) in [
            ("owner-web", "worker"),
            ("router", "router"),
            ("receiver", "worker"),
        ] {
            let said = keeper.admin(&["add-principal", name, "--role", role]);
            let token = said.split_whitespace().last().expect("a token").to_owned();
            keeper.tokens.push((name.into(), token));
        }
        keeper.start();
        keeper
    }

    /// A module of the keeper with the environment of the database fixture.
    fn module(&self, name: &str) -> Command {
        let mut command = Command::new(self.database.get_program());
        for (key, value) in self.database.get_envs() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        command
            .env("HOME", &self.home)
            .args(["-m", name, "--config"])
            .arg(&self.config);
        command
    }

    fn admin(&self, args: &[&str]) -> String {
        let output = self
            .module("plangraph.keeper.cli")
            .arg("admin")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    pub fn start(&mut self) {
        stop(&mut self.daemon);
        let child = self
            .module("plangraph.keeper.daemon")
            .args(["--port", &self.port.to_string()])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        self.daemon = Some(child);
        let port = self.port;
        wait_until("the keeper listens", || {
            TcpStream::connect(("127.0.0.1", port)).is_ok()
        });
    }

    pub fn stop(&mut self) {
        stop(&mut self.daemon);
    }

    pub fn token(&self, who: &str) -> &str {
        let token = self.tokens.iter().find(|(name, _)| name == who);
        &token.expect("a principal").1
    }

    pub fn call(&self, verb: &str, body: Option<&Value>) -> Value {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .build()
            .into();
        let url = format!("http://127.0.0.1:{}/v1/{verb}", self.port);
        let bearer = format!("Bearer {}", self.token("router"));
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
        let text = response.body_mut().read_to_string().unwrap();
        assert_eq!(status, 200, "{verb}: {text}");
        serde_json::from_str(&text).unwrap()
    }

    /// `plangraph owner …` as the router reads it.
    pub fn owner(&self, args: &[&str]) -> Value {
        let token = self.home.join("router.token");
        secret(&token, self.token("router"));
        let output = plangraph()
            .arg("owner")
            .args(args)
            .env("HOME", &self.home)
            .env("PG_URL", format!("http://127.0.0.1:{}", self.port))
            .env("PG_TOKEN_FILE", token)
            .env_remove("PLANGRAPH_ENV_FILE")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.stop();
    }
}

/// This test binary again, serving as `plangraph owner serve` does but for its own user.
pub struct Service {
    config: PathBuf,
    pub socket: PathBuf,
    child: Option<Child>,
}

impl Service {
    pub fn new(config: PathBuf, socket: PathBuf) -> Self {
        Self::with_stderr(config, socket, Stdio::inherit())
    }

    /// Start the fixture service with captured diagnostics.
    pub fn with_stderr(config: PathBuf, socket: PathBuf, stderr: Stdio) -> Self {
        let mut service = Self {
            config,
            socket,
            child: None,
        };
        service.start(stderr);
        service
    }

    pub fn restart(&mut self) {
        self.start(Stdio::inherit());
    }

    /// Replace the child and wait for the new service socket.
    fn start(&mut self, stderr: Stdio) {
        stop(&mut self.child);
        let _ = std::fs::remove_file(&self.socket);
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "kept::the_service_of_the_kept_test"])
            .arg("--nocapture")
            .env(CONFIG_ENV, &self.config)
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .unwrap();
        self.child = Some(child);
        let socket = self.socket.clone();
        wait_until("the service listens", || {
            UnixStream::connect(&socket).is_ok()
        });
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}
