//! Witness fixture review seats through the response-side gateway call log.
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

pub(crate) struct Gateway {
    pub(crate) url: String,
    done: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !thread::panicking() {
                result.expect("gateway witness fixture failed");
            }
        }
    }
}

/// Serve response-side telemetry for the exact request tags used by the review owner.
pub(crate) fn gateway(state: PathBuf) -> Gateway {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let done = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&done);
    let worker = thread::spawn(move || {
        while !stopped.load(Ordering::Acquire) {
            let (mut stream, _) = match listener.accept() {
                Ok(socket) => socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("gateway accept: {error}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = String::new();
            let mut reader = BufReader::new(&mut stream);
            reader.read_line(&mut request).unwrap();
            let target = request.split_ascii_whitespace().nth(1).unwrap_or("");
            let reply = target.split_once("sessionTag=").and_then(|(_, query)| {
                let tag = query.split('&').next()?;
                let (run, _) = tag.strip_prefix("plangraph-")?.split_once("-job-")?;
                if !pg_worker_core::run::record::valid_run_id(run) {
                    return None;
                }
                let record: Value = serde_json::from_slice(&fs::read(state.join("runs").join(run).join("record.json")).ok()?).ok()?;
                let attempt = record["attempts"].as_array()?.last()?;
                let model = attempt["leg"]["model"].as_str()?;
                // A test may name another finish than the normal one for every attempt.
                let finish = fs::read_to_string(state.join("gateway-finish"))
                    .unwrap_or_else(|_| "stop".into());
                Some(json!([{"sessionTag":tag,"model":model,"status":200,"finishReason":finish}]))
            }).unwrap_or_else(|| json!([]));
            let bytes = serde_json::to_vec(&reply).unwrap();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
            }
            drop(reader);
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
            stream.write_all(&bytes).unwrap();
        }
    });
    Gateway {
        url,
        done,
        worker: Some(worker),
    }
}
