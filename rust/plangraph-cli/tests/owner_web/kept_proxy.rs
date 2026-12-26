//! Proxy the test page to the owner service and allow a stored Keeper reply to be lost.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// The headers the sidecar passes on; `doors.rs` holds the same list against `nginx.conf`.
const PASSED: [&str; 5] = [
    "Host",
    "Origin",
    "Sec-Fetch-Site",
    "Content-Type",
    "Plangraph-Login",
];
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
