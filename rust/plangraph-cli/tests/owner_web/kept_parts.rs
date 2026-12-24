//! The real parts of the hand-run test: the keeper daemon on a scratch PostgreSQL, the service
//! as a process of its own, a relay to the keeper that can lose a reply, and a proxy that does
//! for the page what the login proxy and `deploy/keeper-proxy/nginx.conf` do.
use super::keeper_postgres::{self, KeeperCommand};
use super::support::secret;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The headers the sidecar passes on; `doors.rs` holds the same list against `nginx.conf`.
const PASSED: [&str; 5] = [
    "Host",
    "Origin",
    "Sec-Fetch-Site",
    "Content-Type",
    "Plangraph-Login",
];
/// The service started by this test reads its configuration from here.
pub const CONFIG_ENV: &str = "OWNER_WEB_KEPT_CONFIG";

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
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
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
        let mut service = Self {
            config,
            socket,
            child: None,
        };
        service.restart();
        service
    }

    pub fn restart(&mut self) {
        stop(&mut self.child);
        let _ = std::fs::remove_file(&self.socket);
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "kept::the_service_of_the_kept_test"])
            .arg("--nocapture")
            .env(CONFIG_ENV, &self.config)
            .stdout(Stdio::null())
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

struct Message {
    first: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Message {
    /// One HTTP request, its body by `Content-Length`; `None` when nothing came.
    fn read(stream: &TcpStream) -> Option<Self> {
        let mut reader = BufReader::new(stream);
        let mut first = String::new();
        reader.read_line(&mut first).ok()?;
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).ok()?;
            let Some((name, value)) = line.trim_end().split_once(':') else {
                break;
            };
            headers.push((name.to_owned(), value.trim().to_owned()));
        }
        let mut message = Self {
            first: first.trim_end().to_owned(),
            headers,
            body: Vec::new(),
        };
        let length = message.header("content-length");
        message.body = vec![0; length.and_then(|v| v.parse().ok()).unwrap_or(0)];
        reader.read_exact(&mut message.body).ok()?;
        (!message.first.is_empty()).then_some(message)
    }

    fn header(&self, name: &str) -> Option<&str> {
        let found = self
            .headers
            .iter()
            .find(|(held, _)| held.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.as_str())
    }

    fn write(&self, to: &mut impl Write, headers: &[(&str, &str)]) -> std::io::Result<()> {
        let mut text = format!("{}\r\n", self.first);
        for (name, value) in headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        text.push_str(&format!(
            "Connection: close\r\nContent-Length: {}\r\n\r\n",
            self.body.len()
        ));
        to.write_all(text.as_bytes())?;
        to.write_all(&self.body)
    }
}

/// A whole response of one connection, told to close it.
fn answered(mut from: impl Read) -> Vec<u8> {
    let mut response = Vec::new();
    let _ = from.read_to_end(&mut response);
    if let Some(at) = response.windows(2).position(|pair| pair == b"\r\n") {
        response.splice(at..at, *b"\r\nConnection: close");
    }
    response
}

/// What the relay is told to lose, and how many replies of a stored message it has lost.
#[derive(Default)]
pub struct Losing {
    pub next: AtomicBool,
    pub replies: AtomicUsize,
}

/// Between the service and the keeper; with `next` set, the next stored message stays unanswered.
pub fn relay(keeper_port: u16) -> (String, Arc<Losing>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let lose = Arc::new(Losing::default());
    let flag = lose.clone();
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let flag = flag.clone();
            std::thread::spawn(move || {
                let Some(request) = Message::read(&client) else {
                    return;
                };
                let Ok(mut keeper) = TcpStream::connect(("127.0.0.1", keeper_port)) else {
                    return;
                };
                let headers: Vec<(&str, &str)> = request
                    .headers
                    .iter()
                    .filter(|(name, _)| {
                        !["connection", "content-length"]
                            .contains(&name.to_ascii_lowercase().as_str())
                    })
                    .map(|(name, value)| (name.as_str(), value.as_str()))
                    .collect();
                if request.write(&mut keeper, &headers).is_err() {
                    return;
                }
                let response = answered(keeper);
                if request.first.contains("/v1/post_message")
                    && response.starts_with(b"HTTP/1.1 200")
                    && flag.next.swap(false, Ordering::SeqCst)
                {
                    flag.replies.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                let _ = client.write_all(&response);
            });
        }
    });
    (url, lose)
}

/// What the browser's test may do to the parts, below `/__test__/`.
pub type Control = Box<dyn FnMut(&str) -> Value + Send>;

pub struct Proxy {
    pub origin: String,
    listener: TcpListener,
}

impl Proxy {
    pub fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        Self { origin, listener }
    }

    /// Serve the built page and its data, and pass `/next/api/` to the service's socket with
    /// the login of `login`, whatever the client says itself.
    pub fn serve(
        self,
        folders: [PathBuf; 2],
        socket: PathBuf,
        login: Arc<Mutex<String>>,
        control: Control,
    ) -> Serving {
        let host = self.origin.strip_prefix("http://").unwrap().to_owned();
        let address = self.listener.local_addr().unwrap();
        let control = Arc::new(Mutex::new(control));
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let accept = std::thread::spawn(move || {
            for mut client in self.listener.incoming().flatten() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let (folders, socket) = (folders.clone(), socket.clone());
                // A connection that stays open holds no part of the control.
                let control = Arc::downgrade(&control);
                let (login, host) = (login.clone(), host.clone());
                std::thread::spawn(move || {
                    let Some(request) = Message::read(&client) else {
                        return;
                    };
                    let response = if request.header("host") != Some(host.as_str()) {
                        reply(404, "text/plain", b"")
                    } else {
                        let target = request.first.split(' ').nth(1).unwrap_or_default();
                        let path = target.split('?').next().unwrap_or_default();
                        if let Some(order) = path.strip_prefix("/__test__/") {
                            let Some(control) = control.upgrade() else {
                                return;
                            };
                            let done = (control.lock().unwrap())(order);
                            reply(200, "application/json", done.to_string().as_bytes())
                        } else if path.starts_with("/next/api/") {
                            let user = login.lock().unwrap().clone();
                            forward(&request, &socket, &user)
                        } else {
                            file(&folders, path)
                        }
                    };
                    let _ = client.write_all(&response);
                });
            }
        });
        Serving {
            address,
            stopped,
            accept: Some(accept),
        }
    }
}

/// A serving proxy; dropping it stops it and lets go of what its control holds.
pub struct Serving {
    address: SocketAddr,
    stopped: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        // The accept waits for a connection; this one ends the wait.
        let _ = TcpStream::connect(self.address);
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
    }
}

fn forward(request: &Message, socket: &Path, user: &str) -> Vec<u8> {
    let Ok(mut service) = UnixStream::connect(socket) else {
        return reply(502, "text/plain", b"");
    };
    let mut headers: Vec<(&str, &str)> = PASSED
        .iter()
        .filter_map(|name| Some((*name, request.header(name)?)))
        .collect();
    headers.push(("Remote-User", user));
    if request.write(&mut service, &headers).is_err() {
        return reply(502, "text/plain", b"");
    }
    answered(service)
}

/// A file of the built page or of the published data.
fn file(folders: &[PathBuf; 2], path: &str) -> Vec<u8> {
    let name = match path.trim_start_matches('/') {
        "" => "index.html",
        name => name,
    };
    let found = (!name.contains(".."))
        .then(|| {
            folders
                .iter()
                .find_map(|f| std::fs::read(f.join(name)).ok())
        })
        .flatten();
    let kind = match name.rsplit('.').next() {
        Some("html") => "text/html",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    };
    match found {
        Some(body) => reply(200, kind, &body),
        None => reply(404, "text/plain", b""),
    }
}

fn reply(status: u16, kind: &str, body: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    response
}
