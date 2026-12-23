//! A Keeper stand-in that accepts each split-review reconciliation and records it.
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

/// Answer a reconciliation as the Keeper does for an accepted request.
fn receipt(request: &Value) -> Value {
    let families = request["families"].as_array().unwrap();
    let negative = families.iter().any(|row| row["verdict"] != "PASS");
    let rows: Vec<_> = families
        .iter()
        .map(|row| {
            let disposition = match (row["verdict"] != "PASS", negative) {
                (true, _) => "changes_requested",
                (false, true) => "recorded",
                (false, false) => "passed",
            };
            json!({"family":row["family"],"delivery_id":row["delivery_id"],
                "source_run_ids":row["source_run_ids"],"disposition":disposition})
        })
        .collect();
    let runs: std::collections::BTreeSet<_> = families
        .iter()
        .flat_map(|row| row["source_run_ids"].as_array().unwrap())
        .filter_map(Value::as_str)
        .collect();
    let accepted =
        (!negative).then(|| json!({"head":request["head"],"accepted_at":1,"seat_runs":runs}));
    json!({"version":1,"key":request["key"],"epoch":request["epoch"],"round":request["round"],
        "head":request["head"],"families":rows,"head_acceptance":accepted})
}

pub(super) struct Keeper {
    pub(super) url: String,
    pub(super) requests: Arc<Mutex<Vec<Value>>>,
    done: Arc<AtomicBool>,
}

impl Keeper {
    pub(super) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(AtomicBool::new(false));
        let (log, stopped) = (Arc::clone(&requests), Arc::clone(&done));
        thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let (mut first, mut length, mut authorized) = (String::new(), 0, false);
                reader.read_line(&mut first).unwrap();
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                        break;
                    }
                    authorized |= header.trim_end().ends_with("Bearer fixture");
                    if let Some((name, value)) = header.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                drop(reader);
                let posted = first.starts_with("POST /v1/part_review_reconcile ");
                let (status, reply) = if posted && authorized {
                    let request: Value = serde_json::from_slice(&body).unwrap();
                    let reply = receipt(&request);
                    log.lock().unwrap().push(request);
                    ("200 OK", reply)
                } else {
                    (
                        "404 Not Found",
                        json!({"error":"not_found","msg":"no route"}),
                    )
                };
                let reply = reply.to_string();
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
            }
        });
        Self {
            url,
            requests,
            done,
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}
