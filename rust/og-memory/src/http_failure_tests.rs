//! The sync write path against a stateful loopback graph: one file's failure stays
//! its own, and its reason names the step and the class of the server's answer.
use crate::{
    http::Http,
    import::{apply, prepare, Entry, Plan, Status},
    io::Memory,
};
use serde_json::{json, Value};
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    os::unix::fs::OpenOptionsExt,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

/// A minimal companion graph; `answer` overrides one query's next reply.
#[derive(Default)]
struct Graph {
    records: Vec<Value>,
    states: Vec<Value>,
    commit: u32,
    answer: Option<(&'static str, u16, &'static str)>,
}

impl Graph {
    fn head(&self) -> String {
        format!("c{}", self.commit)
    }
    fn reply(&mut self, headers: &str, request: &Value) -> (u16, String) {
        let query = request["query"].as_str().unwrap();
        if let Some((name, status, body)) = self.answer {
            if query.contains(name) {
                self.answer = None;
                return (status, body.into());
            }
        }
        let head = self.head();
        if query.contains("memorySnapshot") {
            return (200, json!({"graph_commit_id": head}).to_string());
        }
        if query.contains("memoryRecall") {
            let rows = if query.contains("memoryRecallRecords") {
                &self.records
            } else {
                &self.states
            };
            return (
                200,
                json!({"graph_commit_id": request["snapshot"], "row_count": rows.len(),
                    "rows": rows})
                .to_string(),
            );
        }
        if !headers.contains(&format!("omnigraph-if-graph-commit: {head}\r\n")) {
            return (412, "{}".into());
        }
        let row = request["params"].clone();
        let table = if query.contains("insert MemoryRecord") {
            &mut self.records
        } else {
            &mut self.states
        };
        table.retain(|r| (&r["slug"], &r["kind"]) != (&row["slug"], &row["kind"]));
        table.push(row);
        self.commit += 1;
        let commit = json!({"graph_commit_id": self.head(), "created_at": 1,
            "graph_manifest_version": 1});
        (200, json!({ "commit": commit }).to_string())
    }
}

fn serve(mut stream: TcpStream, graph: &Mutex<Graph>) {
    stream.set_nonblocking(false).unwrap();
    let (headers, body) = Http::read_fixture_request(&mut stream).unwrap();
    let request: Value = serde_json::from_slice(&body).unwrap();
    let (status, body) = graph.lock().unwrap().reply(&headers, &request);
    // A client that refuses an oversized body closes early.
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// A writer session against `graph`; the server thread ends with the test process.
fn session(graph: &Arc<Mutex<Graph>>) -> Memory<Http> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let base = format!("http://{}/graphs/local", listener.local_addr().unwrap());
    let directory = tempfile::tempdir().unwrap();
    let token = directory.path().join("token");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&token)
        .unwrap()
        .write_all(b"local-fixture")
        .unwrap();
    let client = Http::new(&base, &token, Duration::from_secs(20)).unwrap();
    let graph = Arc::clone(graph);
    thread::spawn(move || {
        for stream in listener.incoming() {
            serve(stream.unwrap(), &graph);
        }
    });
    Memory::new(client)
}

fn file(name: &str, body: &str) -> (String, Vec<u8>) {
    let text = format!("---\nname: n\nmetadata:\n  type: feedback\n---\n{body}\n");
    (name.into(), text.into_bytes())
}

/// The path `og-memory sync` takes for one memory directory.
fn import(memory: &mut Memory<Http>, files: &[(String, Vec<u8>)]) -> Vec<Entry> {
    let caps = crate::http::capabilities();
    let plan = Plan {
        project: "plangraph",
        actor: "scanner@a",
        source_prefix: "-srv-code-plangraph",
    };
    let candidates = prepare(&caps, &plan, files);
    apply(memory, &caps, &plan, candidates, false)
}

fn reasons(entries: &[Entry]) -> Vec<Option<&str>> {
    entries.iter().map(|e| e.reason.as_deref()).collect()
}

#[test]
fn a_failed_state_write_blocks_only_its_file_and_heals_on_the_next_run() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    graph.lock().unwrap().answer = Some(("saveMemoryState", 412, "{}"));
    let mut memory = session(&graph);
    let files = [file("a.md", "First rule."), file("b.md", "Second rule.")];
    let first = import(&mut memory, &files);
    assert_eq!(
        reasons(&first),
        [
            Some("PartialPublication { commit: \"c1\", cause: Conflict } (write-state: http-412)"),
            None
        ]
    );
    assert!(first[0].transport_failure());
    assert_eq!(first[1].status, Status::Verified);
    let second = import(&mut memory, &files);
    assert_eq!(
        second.iter().map(|e| e.status).collect::<Vec<_>>(),
        [Status::Verified, Status::Duplicate]
    );
}

#[test]
fn a_refused_write_names_its_step_and_status_and_never_the_content() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    graph.lock().unwrap().answer = Some((
        "insert MemoryRecord",
        403,
        r#"{"error":"Private rule body is not allowed"}"#,
    ));
    let mut memory = session(&graph);
    let entries = import(
        &mut memory,
        &[
            file("a.md", "Private rule body"),
            file("b.md", "Other rule"),
        ],
    );
    assert_eq!(
        reasons(&entries),
        [
            Some("Unverified (write-record: http-403, read-back: fact absent)"),
            None
        ]
    );
    assert!(entries[0].transport_failure());
}

#[test]
fn an_unchanged_graph_answer_is_told_apart_from_a_refusal() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    graph.lock().unwrap().answer = Some(("insert MemoryRecord", 200, r#"{"commit":null}"#));
    let mut memory = session(&graph);
    let entries = import(&mut memory, &[file("a.md", "A rule.")]);
    assert_eq!(
        reasons(&entries),
        [Some(
            "Unverified (write-record: commit-null, read-back: fact absent)"
        )]
    );
}

#[test]
fn a_failed_read_names_its_step_and_answer_class() {
    for (query, status, body, reason) in [
        (
            "memorySnapshot",
            401,
            "{}",
            "Unavailable (read-head: http-401)",
        ),
        (
            "memoryRecallRecords",
            400,
            "{}",
            "Unavailable (read-records: http-400)",
        ),
        (
            "memoryRecallStates",
            200,
            "no json",
            "Unverified (read-states: not-json)",
        ),
        (
            "memoryRecallStates",
            200,
            r#"{"rows":[]}"#,
            "Unverified (read-states: incomplete-answer)",
        ),
        (
            "memoryRecallRecords",
            200,
            r#"{"graph_commit_id":"other","row_count":0,"rows":[]}"#,
            "Unverified (read-records: other-commit)",
        ),
    ] {
        let graph = Arc::new(Mutex::new(Graph::default()));
        graph.lock().unwrap().answer = Some((query, status, body));
        let entries = import(&mut session(&graph), &[file("a.md", "A rule.")]);
        assert_eq!(reasons(&entries), [Some(reason)]);
    }
}

#[test]
fn an_unreadable_stored_record_names_its_missing_field() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let files = [file("a.md", "A rule.")];
    let mut memory = session(&graph);
    assert_eq!(import(&mut memory, &files)[0].status, Status::Verified);
    graph.lock().unwrap().records[0]["actor"] = Value::Null;
    assert_eq!(
        reasons(&import(&mut memory, &files)),
        [Some("Unverified (decode: missing actor)")]
    );
}

#[test]
fn a_project_larger_than_one_mebibyte_is_still_read_and_written() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    let files: Vec<_> = (0..7)
        .map(|n| file(&format!("rule-{n}.md"), &"a plain word ".repeat(16_000)))
        .collect();
    let entries = import(&mut memory, &files);
    assert_eq!(reasons(&entries), [None; 7]);
}
