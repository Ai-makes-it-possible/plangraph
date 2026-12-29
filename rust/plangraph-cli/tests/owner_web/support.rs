//! The service on a socket in a temporary folder before the stub keeper, and a client that
//! writes each header itself.
use super::kept_parts::Service;
pub use super::stub::Fault;
use super::stub::{answer_keeper, two_choices, Keeper, TOKEN};
use plangraph_cli::owner_web::{bind, question_digest, serve, Config};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const HOST: &str = "plan.example.invalid";
pub const ORIGIN: &str = "https://plan.example.invalid";
pub const OWNER: &str = "owner";

pub struct Web {
    pub dir: tempfile::TempDir,
    pub socket: PathBuf,
    keeper: Arc<Mutex<Keeper>>,
    url: String,
}

/// The peer rule of the tests: their own user, where the binary admits only the proxy.
pub fn own_uid(uid: u32) -> bool {
    // SAFETY: getuid cannot fail and has no preconditions.
    uid == unsafe { libc::getuid() }
}

/// Write a token file, closed to others.
pub fn secret(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

pub fn config_text(dir: &Path, url: &str, socket: &Path, start_order: &str) -> String {
    let token = dir.join("token");
    secret(&token, &format!("{TOKEN}\n"));
    format!(
        "owner_login = \"{OWNER}\"\norigin = \"{ORIGIN}\"\nsocket = \"{}\"\nproxy_uid = 4000000\n\
         keeper_url = \"{url}\"\ntoken_file = \"{}\"\nstart_order = {start_order}\n\
         default_receiver = \"router\"\n[receivers]\ndemo = \"demo-lead\"\n",
        socket.display(),
        token.display()
    )
}

impl Web {
    pub fn new() -> Self {
        let keeper = Arc::new(Mutex::new(Keeper::default()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let shared = keeper.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = shared.clone();
                std::thread::spawn(move || answer_keeper(stream, &shared));
            }
        });
        {
            let mut keeper = keeper.lock().unwrap();
            keeper.item("demo:ASK", "question", two_choices());
        }
        let dir = tempfile::tempdir().unwrap();
        let mut web = Self {
            dir,
            socket: PathBuf::new(),
            keeper,
            url,
        };
        web.socket = web.instance("main", "[\"demo\", \"tools\"]", own_uid);
        web
    }

    /// Start one more service on the same keeper, as after a restart.
    pub fn instance(&self, name: &str, start_order: &str, allow: fn(u32) -> bool) -> PathBuf {
        self.instance_with(name, start_order, "", allow)
    }

    /// `instance` with further settings, which stand before the file's tables.
    pub fn instance_with(
        &self,
        name: &str,
        start_order: &str,
        extra: &str,
        allow: fn(u32) -> bool,
    ) -> PathBuf {
        let socket = self.dir.path().join(format!("{name}.sock"));
        let file = self.dir.path().join(format!("{name}.toml"));
        let text =
            extra.to_owned() + &config_text(self.dir.path(), &self.url, &socket, start_order);
        std::fs::write(&file, text).unwrap();
        let config = Config::load(&file, self.dir.path()).unwrap();
        let listener = bind(&config).unwrap();
        std::thread::spawn(move || serve(listener, config, allow).unwrap());
        socket
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Start the notice service and capture the diagnostics before its first delivery round.
    pub fn notice_instance(&self, pass: &Path) -> (Service, String) {
        let dir = self.dir.path();
        let socket = dir.join("notices.sock");
        let config = dir.join("notices.toml");
        let settings = format!("pass_dir = \"{}\"\n", pass.display());
        let text = settings + &config_text(dir, self.url(), &socket, "[\"demo\"]");
        std::fs::write(&config, text).unwrap();
        let stderr = dir.join("notices.stderr");
        let capture = std::fs::File::create(&stderr).unwrap();
        let service = Service::with_stderr(config, socket, capture.into());
        let started = Instant::now();
        while !pass.join("owner-web.sent.json").is_file() {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "no startup round"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        (service, std::fs::read_to_string(stderr).unwrap())
    }

    pub fn keeper(&self) -> MutexGuard<'_, Keeper> {
        self.keeper.lock().unwrap()
    }

    pub fn send(&self, request: &Request) -> (u16, Value) {
        call(&self.socket, request)
    }

    pub fn answer(
        &self,
        id: u64,
        key: &str,
        options: &[&str],
        text: &str,
        replaces: i64,
    ) -> (u16, Value) {
        let mut request = answer(id, key, options, text, replaces);
        let item = self.keeper().find(key).cloned();
        if let Some(item) = item {
            request = request.showing(&item);
        }
        self.send(&request)
    }

    pub fn state(&self) -> Value {
        let (status, state) = self.send(&Request::get("/next/api/state"));
        assert_eq!(status, 200, "{state}");
        state
    }
}

pub fn uuid(n: u64) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// An answer to the question every stub keeper starts with.
pub fn answer(id: u64, key: &str, options: &[&str], text: &str, replaces: i64) -> Request {
    let shown = question_digest(&json!({"choices": two_choices()}));
    let body = json!({"request_id": uuid(id), "key": key, "options": options, "text": text,
        "replaces": replaces, "shown": shown});
    Request::post("/next/api/answer", &body)
}

#[derive(Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    /// The same answer from a page that showed `item`.
    pub fn showing(self, item: &Value) -> Self {
        self.field("shown", json!(question_digest(item)))
    }

    pub fn field(mut self, name: &str, value: Value) -> Self {
        let mut body: Value = serde_json::from_str(&self.body).unwrap();
        body[name] = value;
        self.body = body.to_string();
        self
    }

    pub fn get(path: &str) -> Self {
        let headers = [("Host", HOST), ("Remote-User", OWNER)]
            .map(|(name, value)| (name.to_owned(), value.to_owned()));
        Self {
            method: "GET".into(),
            path: path.into(),
            headers: headers.into(),
            body: String::new(),
        }
    }

    pub fn post(path: &str, body: &Value) -> Self {
        // The page names the login it made the write for.
        let mut request = Self::get(path)
            .add("Origin", ORIGIN)
            .add("Content-Type", "application/json")
            .add("Plangraph-Login", OWNER);
        request.method = "POST".into();
        request.body = body.to_string();
        request
    }

    pub fn without(mut self, name: &str) -> Self {
        self.headers.retain(|(n, _)| n != name);
        self
    }

    pub fn add(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// With `Remote-User` also the login the write names, as a page of that login does; a test
    /// for another name sets `Plangraph-Login` after it.
    pub fn with(mut self, name: &str, value: &str) -> Self {
        let names = self.headers.iter().any(|(n, _)| n == "Plangraph-Login");
        if name == "Remote-User" && names {
            self = self.with("Plangraph-Login", value);
        }
        self.without(name).add(name, value)
    }
}

/// Send a request to a particular service instance and require a response.
pub fn call(socket: &Path, request: &Request) -> (u16, Value) {
    send(socket, request).expect("the service answered")
}

/// `None` when the connection closed without a response.
pub fn send(socket: &Path, request: &Request) -> Option<(u16, Value)> {
    let mut stream = UnixStream::connect(socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut text = format!("{} {} HTTP/1.1\r\n", request.method, request.path);
    for (name, value) in &request.headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str(&format!(
        "Content-Length: {}\r\n\r\n{}",
        request.body.len(),
        request.body
    ));
    let _ = stream.write_all(text.as_bytes());
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    let response = String::from_utf8(response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, serde_json::from_str(body).unwrap_or(Value::Null)))
}
