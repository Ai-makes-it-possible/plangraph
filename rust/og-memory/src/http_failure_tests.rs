//! The sync write path against a stateful loopback graph: one file's failure stays
//! its own, and its reason names the step and the class of the server's answer.
use crate::{
    http::Http,
    import::{apply, prepare, Entry, Plan, Status},
    io::Memory,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Write,
    net::{TcpListener, TcpStream},
    os::unix::fs::OpenOptionsExt,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

#[path = "http_decision_tests.rs"]
mod decisions;

/// What another writer does to the graph between two requests of the client.
type Change = Box<dyn FnOnce(&mut Graph) + Send>;

/// A minimal companion graph. `answer` overrides one reply to a query, after
/// `skip` of them; `other` runs before a query, after its count; `no_op`
/// answers an identical insert with `commit: null`.
#[derive(Default)]
struct Graph {
    records: Vec<Value>,
    states: Vec<Value>,
    /// The records at each published commit, for a historical snapshot.
    past: BTreeMap<String, Vec<Value>>,
    commit: u32,
    answer: Option<(&'static str, u16, &'static str)>,
    skip: usize,
    other: Option<(&'static str, usize, Change)>,
    no_op: bool,
    /// Writes left before the writer is gone: every later request is refused.
    stop_after: Option<usize>,
}

impl Graph {
    fn head(&self) -> String {
        format!("c{}", self.commit)
    }
    /// Upsert one row by its key and publish it as the next commit.
    fn put(&mut self, record: bool, row: Value) {
        let table = if record {
            &mut self.records
        } else {
            &mut self.states
        };
        table.retain(|r| (&r["slug"], &r["kind"]) != (&row["slug"], &row["kind"]));
        table.push(row);
        self.commit += 1;
        self.past.insert(self.head(), self.records.clone());
    }
    fn reply(&mut self, headers: &str, request: &Value) -> (u16, String) {
        let query = request["query"].as_str().unwrap();
        if self.stop_after == Some(0) {
            return (403, "{}".into());
        }
        if let Some((name, status, body)) = self.answer {
            if query.contains(name) {
                if self.skip == 0 {
                    self.answer = None;
                    return (status, body.into());
                }
                self.skip -= 1;
            }
        }
        if let Some((name, count, change)) = self.other.take() {
            if !query.contains(name) {
                self.other = Some((name, count, change));
            } else if count > 0 {
                self.other = Some((name, count - 1, change));
            } else {
                change(self);
            }
        }
        let head = self.head();
        if query.contains("memorySnapshot") {
            return (200, json!({"graph_commit_id": head}).to_string());
        }
        if query.contains("memoryRecall") {
            let rows = if !query.contains("memoryRecallRecords") {
                self.states.clone()
            } else if request["snapshot"] == json!(head) {
                self.records.clone()
            } else {
                let at = request["snapshot"].as_str().unwrap();
                self.past.get(at).cloned().unwrap_or_default()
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
        let record = query.contains("insert MemoryRecord");
        let table = if record { &self.records } else { &self.states };
        if self.no_op && table.contains(&row) {
            return (200, json!({ "commit": null }).to_string());
        }
        self.put(record, row);
        self.stop_after = self.stop_after.map(|left| left - 1);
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

fn typed(claude_type: &str, name: &str, body: &str) -> (String, Vec<u8>) {
    let text = format!("---\nname: n\nmetadata:\n  type: {claude_type}\n---\n{body}\n");
    (name.into(), text.into_bytes())
}

fn file(name: &str, body: &str) -> (String, Vec<u8>) {
    typed("feedback", name, body)
}

/// The path `og-memory sync` takes for one memory directory.
fn import(memory: &mut Memory<Http>, files: &[(String, Vec<u8>)]) -> Vec<Entry> {
    import_as(memory, "scanner@a", files)
}

fn import_as(memory: &mut Memory<Http>, actor: &str, files: &[(String, Vec<u8>)]) -> Vec<Entry> {
    let caps = crate::http::capabilities();
    let plan = Plan {
        project: "plangraph",
        actor,
        source_prefix: "-srv-code-plangraph",
    };
    let candidates = prepare(&caps, &plan, files);
    apply(memory, &caps, &plan, candidates, false)
}

fn reasons(entries: &[Entry]) -> Vec<Option<&str>> {
    entries.iter().map(|e| e.reason.as_deref()).collect()
}

/// A graph where the first state write is refused: that record stays unfinished.
fn refusing_one_state(no_op: bool) -> Arc<Mutex<Graph>> {
    Arc::new(Mutex::new(Graph {
        answer: Some(("saveMemoryState", 412, "{}")),
        no_op,
        ..Graph::default()
    }))
}

#[test]
fn a_failed_state_write_blocks_only_its_file_and_an_identical_retry_finishes_it() {
    for no_op in [false, true] {
        let graph = refusing_one_state(no_op);
        let mut memory = session(&graph);
        let files = [file("a.md", "First rule."), file("b.md", "Second rule.")];
        let first = import(&mut memory, &files);
        assert_eq!(
            reasons(&first),
            [
                Some(
                    "PartialPublication { commit: \"c1\", cause: Conflict } (write-state: http-412)"
                ),
                None
            ]
        );
        assert!(first[0].transport_failure());
        assert_eq!(first[1].status, Status::Verified);
        let saved = memory.recall("plangraph").unwrap().saved;
        assert_eq!(saved.len(), 1, "an unfinished record is not recalled");
        let second = import(&mut memory, &files);
        assert_eq!(reasons(&second), [None, None], "no_op={no_op}");
        assert_eq!(
            second.iter().map(|e| e.status).collect::<Vec<_>>(),
            [Status::Verified, Status::Duplicate]
        );
        assert_eq!(memory.recall("plangraph").unwrap().saved.len(), 2);
    }
}

#[test]
fn another_actor_never_replaces_an_unfinished_record() {
    let graph = refusing_one_state(false);
    let mut memory = session(&graph);
    import(&mut memory, &[file("a.md", "First rule.")]);
    let (records, commit) = {
        let graph = graph.lock().unwrap();
        (graph.records.clone(), graph.commit)
    };
    for body in ["Another rule.", "First rule."] {
        let entries = import_as(&mut memory, "scanner@b", &[file("a.md", body)]);
        assert_eq!(reasons(&entries), [Some("AwaitingUnfinishedRecord")]);
    }
    let graph = graph.lock().unwrap();
    assert_eq!((&graph.records, graph.commit), (&records, commit));
}

#[test]
fn other_content_at_an_unfinished_key_keeps_it_as_history_first() {
    for (no_op, claude_type) in [
        (false, "feedback"),
        (true, "feedback"),
        (false, "project"),
        (true, "project"),
    ] {
        let graph = refusing_one_state(no_op);
        let mut memory = session(&graph);
        import(&mut memory, &[file("a.md", "First rule.")]);
        let entries = import(&mut memory, &[typed(claude_type, "a.md", "Second rule.")]);
        assert_eq!(reasons(&entries), [None], "{no_op} {claude_type}");
        let recall = memory.recall("plangraph").unwrap();
        assert_eq!((recall.saved.len(), recall.superseded.len()), (1, 1));
        assert!(recall.saved[0].content.contains("Second rule."));
        assert!(recall.superseded[0].content.contains("First rule."));
    }
}

#[test]
fn an_omitted_commit_is_not_reported_as_a_no_op() {
    for (query, reason) in [
        (
            "insert MemoryRecord",
            "Unverified (write-record: no-receipt, read-back: fact absent)",
        ),
        (
            "saveMemoryState",
            "PartialPublication { commit: \"c1\", cause: Unknown } (write-state: no-receipt)",
        ),
    ] {
        let graph = Arc::new(Mutex::new(Graph::default()));
        graph.lock().unwrap().answer = Some((query, 200, "{}"));
        let entries = import(&mut session(&graph), &[file("a.md", "A rule.")]);
        assert_eq!(reasons(&entries), [Some(reason)]);
    }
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
