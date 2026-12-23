//! A Keeper stand-in for the seat verdict exchange that records every request.
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub(crate) route: String,
    pub(crate) token: String,
    pub(crate) body: Value,
}

#[derive(Default)]
struct Shared {
    requests: Mutex<Vec<Request>>,
    refuse_admission: AtomicBool,
    lose_reply: AtomicBool,
    busy_bind: AtomicBool,
    busy_receipt: AtomicBool,
    closed: AtomicBool,
    done: AtomicBool,
}

pub(crate) struct Keeper {
    pub(crate) url: String,
    shared: Arc<Shared>,
}

impl Keeper {
    pub(crate) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let shared = Arc::new(Shared::default());
        let serving = Arc::clone(&shared);
        thread::spawn(move || {
            while !serving.done.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let (mut first, mut token, mut length) = (String::new(), String::new(), 0);
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                    let Some((name, value)) = header.split_once(':') else {
                        continue;
                    };
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    } else if name.eq_ignore_ascii_case("authorization") {
                        token = value.trim().trim_start_matches("Bearer ").to_owned();
                    }
                }
                let mut body = vec![0; length];
                if reader.read_exact(&mut body).is_err() {
                    continue;
                }
                drop(reader);
                let target = first.split_ascii_whitespace().nth(1).unwrap_or("");
                let route = target
                    .trim_start_matches("/v1/")
                    .split('?')
                    .next()
                    .unwrap_or("")
                    .to_owned();
                let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                serving.requests.lock().unwrap().push(Request {
                    route: route.clone(),
                    token,
                    body: body.clone(),
                });
                let (status, reply) = answer(&serving, &route, &body);
                let reply = reply.to_string();
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
            }
        });
        Self { url, shared }
    }

    pub(crate) fn refuse_admission(&self) {
        self.shared.refuse_admission.store(true, Ordering::Release);
    }

    /// Answer the next receipt with a failure, as if the committed reply was lost.
    pub(crate) fn lose_one_reply(&self) {
        self.shared.lose_reply.store(true, Ordering::Release);
    }

    /// Answer the next bind and the next receipt as the Keeper does while its database is locked.
    pub(crate) fn busy_once(&self) {
        self.shared.busy_bind.store(true, Ordering::Release);
        self.shared.busy_receipt.store(true, Ordering::Release);
    }

    /// Show the item as closed, so no verdict can count for it.
    pub(crate) fn close_item(&self) {
        self.shared.closed.store(true, Ordering::Release);
    }

    /// Every request that named this seat run.
    pub(crate) fn requests(&self, run: &str) -> Vec<Request> {
        let named = |body: &Value| {
            [
                &body["seat_run"],
                &body["binding"]["seat_run"],
                &body["body"]["binding"]["seat_run"],
            ]
            .into_iter()
            .any(|value| value == run)
        };
        self.shared
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| named(&request.body))
            .cloned()
            .collect()
    }
}

/// Reply as the deployed routes do for an accepted request.
fn answer(shared: &Shared, route: &str, body: &Value) -> (&'static str, Value) {
    match route {
        "show" => {
            let state = if shared.closed.load(Ordering::Acquire) {
                "done"
            } else {
                "in_review"
            };
            (
                "200 OK",
                json!({"key":"demo:CHECKED","state":state,"epoch":3,"round":2}),
            )
        }
        "admit_seat_verdict" if shared.refuse_admission.load(Ordering::Acquire) => (
            "409 Conflict",
            json!({"error":"conflict","msg":"seat admission head is no longer current"}),
        ),
        "admit_seat_verdict" => ("200 OK", body.clone()),
        "bind_seat_verdict" if shared.busy_bind.swap(false, Ordering::AcqRel) => (
            "409 Conflict",
            json!({"error":"conflict","msg":"keeper database is busy"}),
        ),
        "bind_seat_verdict" => ("200 OK", json!({"binding":body["binding"]})),
        "write_receipt" if shared.busy_receipt.swap(false, Ordering::AcqRel) => (
            "409 Conflict",
            json!({"error":"conflict","msg":"keeper database is busy"}),
        ),
        "write_receipt" if shared.lose_reply.swap(false, Ordering::AcqRel) => (
            "503 Service Unavailable",
            json!({"error":"unavailable","msg":"try again"}),
        ),
        "write_receipt" => (
            "200 OK",
            json!({"id":body["id"],"result":"ok","reply":{"key":body["body"]["key"]}}),
        ),
        _ => (
            "404 Not Found",
            json!({"error":"not_found","msg":"no route"}),
        ),
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.shared.done.store(true, Ordering::Release);
    }
}
