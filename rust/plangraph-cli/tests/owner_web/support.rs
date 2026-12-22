//! A stub keeper on the loopback address, the service on a socket in a temporary folder and a
//! client that writes each header itself.
use plangraph_cli::owner_web::{bind, serve, Config};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub const HOST: &str = "plan.example.invalid";
pub const ORIGIN: &str = "https://plan.example.invalid";
pub const OWNER: &str = "owner";
const TOKEN: &str = "stub-token";

/// What the stub does with the next `post_message`.
#[derive(Clone, Copy)]
pub enum Fault {
    Refuse,
    /// The row is stored and the answer is lost.
    DropAfterStore,
    /// The answer is lost and the row arrives later, by `deliver_parked`.
    Park,
    /// The keeper says it stored the row and did not.
    Lose,
    /// The stored row has another body.
    Alter,
    /// Another request with this message id and another text stores its row first.
    Rival,
    /// The keeper takes the request and does not answer.
    Block,
}

#[derive(Default)]
pub struct Keeper {
    pub rows: Vec<Value>,
    pub items: BTreeMap<String, Value>,
    pub aliases: BTreeMap<String, String>,
    pub posts: usize,
    pub fault: Option<Fault>,
    /// `messages` ignores the message id it is asked for.
    pub blind: bool,
    hold: bool,
    parked: Vec<Value>,
}

impl Keeper {
    /// Append a row as the keeper would, with `posted_by` from the authenticated caller.
    pub fn add_row(&mut self, posted_by: &str, mut row: Value) -> i64 {
        let seq = self.rows.last().map_or(0, |r| r["seq"].as_i64().unwrap()) + 1;
        row["seq"] = json!(seq);
        row["posted_by"] = json!(posted_by);
        row["delivery"] = json!("unconfirmed");
        self.rows.push(row);
        seq
    }

    pub fn deliver_parked(&mut self) {
        for row in std::mem::take(&mut self.parked) {
            self.add_row("owner-web", row);
        }
    }

    pub fn item(&mut self, key: &str, kind: &str, choices: Value) {
        let item = json!({"key": key, "kind": kind, "state": "open", "waits_on_operator": true,
            "epoch": 1, "choices": choices});
        self.items.insert(key.into(), item);
    }

    fn post(&mut self, fields: Value) -> Option<(u16, Value)> {
        self.posts += 1;
        if matches!(self.fault, Some(Fault::Rival)) {
            self.fault = None;
            let mut rival = fields.clone();
            rival["body"]["text"] = json!("the other request");
            self.add_row("owner-web", rival);
        }
        let existing = self.rows.iter().find(|r| r["msg_id"] == fields["msg_id"]);
        if let Some(row) = existing {
            return Some(if row["body"] == fields["body"] {
                (200, json!({ "row": row }))
            } else {
                (409, json!({"error": "conflict", "msg": "msg_id reused"}))
            });
        }
        let mut stored = fields;
        match self.fault.take() {
            Some(Fault::Refuse) => return Some((403, json!({"error": "forbidden", "msg": "no"}))),
            Some(Fault::Lose) => return Some((200, json!({"row": {}}))),
            Some(Fault::Park) => {
                self.parked.push(stored);
                return None;
            }
            Some(Fault::DropAfterStore) => {
                self.add_row("owner-web", stored);
                return None;
            }
            Some(Fault::Alter) => stored["body"]["at"] = json!("2000-01-01T00:00:00Z"),
            Some(Fault::Block) => {
                self.hold = true;
                return None;
            }
            Some(Fault::Rival) | None => {}
        }
        self.add_row("owner-web", stored);
        Some((200, json!({"row": self.rows.last()})))
    }

    fn reply(
        &mut self,
        path: &str,
        query: &BTreeMap<String, String>,
        body: Value,
    ) -> Option<(u16, Value)> {
        let found = |value: Value| Some((200, value));
        match path {
            "/v1/post_message" => self.post(body),
            "/v1/messages" => {
                let since: i64 = query.get("since").map_or(0, |v| v.parse().unwrap());
                let rows: Vec<&Value> = self
                    .rows
                    .iter()
                    .filter(|r| r["seq"].as_i64().unwrap() > since)
                    .filter(|r| {
                        ["trace_id", "key", "msg_id"]
                            .iter()
                            .filter(|f| !(self.blind && **f == "msg_id"))
                            .all(|f| query.get(*f).is_none_or(|v| r[*f] == v.as_str()))
                    })
                    .take(1000)
                    .collect();
                found(json!({ "rows": rows }))
            }
            "/v1/show" => {
                let key = &query["key"];
                let key = self.aliases.get(key).unwrap_or(key);
                match self.items.get(key) {
                    Some(item) => found(item.clone()),
                    None => Some((404, json!({"error": "not_found", "msg": "no item"}))),
                }
            }
            "/v1/snapshot" => {
                found(json!({"items": self.items.values().collect::<Vec<_>>(), "aliases": {}}))
            }
            _ => Some((404, json!({"error": "not_found", "msg": "unknown path"}))),
        }
    }
}

fn decode(text: &str) -> String {
    let mut bytes = text.bytes();
    let mut out = Vec::new();
    while let Some(byte) = bytes.next() {
        match byte {
            b'%' => {
                let hex = [bytes.next().unwrap(), bytes.next().unwrap()];
                out.push(u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap());
            }
            b'+' => out.push(b' '),
            _ => out.push(byte),
        }
    }
    String::from_utf8(out).unwrap()
}

fn answer_keeper(stream: TcpStream, keeper: &Mutex<Keeper>) {
    let mut reader = BufReader::new(stream);
    let (mut line, mut length, mut token) = (String::new(), 0, String::new());
    reader.read_line(&mut line).unwrap();
    let target = line.split(' ').nth(1).unwrap_or_default().to_owned();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let Some((name, value)) = header.trim_end().split_once(": ") else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().unwrap(),
            "authorization" => token = value.to_owned(),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    assert_eq!(token, format!("Bearer {TOKEN}"));
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect();
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let (reply, hold) = {
        let mut keeper = keeper.lock().unwrap();
        let reply = keeper.reply(path, &query, body);
        (reply, std::mem::take(&mut keeper.hold))
    };
    if hold {
        // Longer than any limit of the service; the connection stays open.
        std::thread::sleep(Duration::from_secs(40));
    }
    if let Some((status, value)) = reply {
        let text = value.to_string();
        let _ = write!(
            reader.get_mut(),
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
    }
}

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
            let two = json!({"options": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}]});
            keeper.item("demo:ASK", "question", two);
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
        let socket = self.dir.path().join(format!("{name}.sock"));
        let file = self.dir.path().join(format!("{name}.toml"));
        let text = config_text(self.dir.path(), &self.url, &socket, start_order);
        std::fs::write(&file, text).unwrap();
        let config = Config::load(&file, self.dir.path()).unwrap();
        let listener = bind(&config).unwrap();
        std::thread::spawn(move || serve(listener, config, allow).unwrap());
        socket
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn keeper(&self) -> MutexGuard<'_, Keeper> {
        self.keeper.lock().unwrap()
    }

    pub fn send(&self, request: &Request) -> (u16, Value) {
        send(&self.socket, request).expect("the service answered")
    }

    pub fn answer(
        &self,
        id: u64,
        key: &str,
        options: &[&str],
        text: &str,
        replaces: i64,
    ) -> (u16, Value) {
        self.send(&answer(id, key, options, text, replaces))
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

pub fn answer(id: u64, key: &str, options: &[&str], text: &str, replaces: i64) -> Request {
    let body = json!({"request_id": uuid(id), "key": key, "options": options, "text": text,
        "replaces": replaces});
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
        let mut request = Self::get(path)
            .add("Origin", ORIGIN)
            .add("Content-Type", "application/json");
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

    pub fn with(self, name: &str, value: &str) -> Self {
        self.without(name).add(name, value)
    }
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
