//! A loopback Keeper for writer starts: no open lanes, and a spec gate that gives its one answer
//! about the first key asked. A claim for spec work is answered late.
use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::Duration,
};

/// What the fake gate says about `demo:BARE`, as its refusal or as its notice.
pub const REFUSAL: &str = "needs_spec: demo:BARE: docs/specs/BARE.md is not on main";

/// Serve on a loopback URL, refusing or noticing; the second value collects the bodies sent to
/// the gate.
pub fn gate_keeper(refuses: bool) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let reply = if line.starts_with("POST /v1/spec_gate?") {
                let body = String::from_utf8(body).unwrap();
                if body.contains("claim_for_spec") {
                    std::thread::sleep(Duration::from_millis(1500));
                }
                seen.lock().unwrap().push(body.clone());
                answer(refuses, &body)
            } else {
                "{\"work_exists\":{\"lanes\":[]}}".to_owned()
            };
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    (url, asked)
}

/// The gate's reply about the first key of `body`.
fn answer(refuses: bool, body: &str) -> String {
    let asked: serde_json::Value = serde_json::from_str(body).unwrap();
    let key = asked["keys"][0].as_str().unwrap_or("demo:BARE");
    let said = REFUSAL.replace("BARE", key.rsplit(':').next().unwrap());
    if refuses {
        format!("{{\"refused\":\"{said}\",\"notices\":[]}}")
    } else {
        format!("{{\"refused\":null,\"notices\":[\"{said}\"]}}")
    }
}
