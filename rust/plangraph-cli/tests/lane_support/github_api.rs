//! A loopback stand-in for the two App endpoints, and throwaway RSA keys for its caller.
#![allow(dead_code)]
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `method path`, the authorization header value and the body of one request.
#[derive(Clone, Debug)]
pub struct Request {
    pub line: String,
    pub authorization: String,
    pub body: String,
}

pub struct Api {
    pub url: String,
    requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Api {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Api {
    /// `answer(line, n)` gives status and body for the `n`th request with that line (from 1).
    pub fn serve(answer: impl Fn(&str, usize) -> (u16, String) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::<Request>::new()));
        let seen = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(300);
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) && Instant::now() < deadline {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let line = line.trim_end().trim_end_matches(" HTTP/1.1").to_string();
                let (mut authorization, mut length) = (String::new(), 0);
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let Some((name, value)) = header.trim_end().split_once(": ") else {
                        break;
                    };
                    match name.to_ascii_lowercase().as_str() {
                        "authorization" => authorization = value.into(),
                        "content-length" => length = value.parse().unwrap(),
                        _ => {}
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let nth = {
                    let mut seen = seen.lock().unwrap();
                    seen.push(Request {
                        line: line.clone(),
                        authorization,
                        body: String::from_utf8(body).unwrap(),
                    });
                    seen.iter().filter(|r| r.line == line).count()
                };
                let (status, body) = answer(&line, nth);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            url,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

/// A token answer that ends `ttl` seconds from now.
pub fn token_body(token: &str, ttl: i64) -> String {
    let end = chrono::Utc::now() + chrono::Duration::seconds(ttl);
    format!(
        r#"{{"token":"{token}","expires_at":"{}"}}"#,
        end.format("%Y-%m-%dT%H:%M:%SZ")
    )
}

/// A fresh key with mode 0600; `traditional` writes the form GitHub hands out.
pub fn write_key(path: &Path, traditional: bool) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut command = std::process::Command::new("openssl");
    command.arg("genrsa");
    if traditional {
        command.arg("-traditional");
    }
    let out = command
        .args(["-out"])
        .arg(path)
        .arg("2048")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
