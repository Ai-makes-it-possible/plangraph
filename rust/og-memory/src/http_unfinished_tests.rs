//! A project on a stateful loopback graph: released data reads as before, and one
//! record or one failed step stays its own.
use crate::{
    adapters,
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

/// A minimal companion graph; `answers` override the next replies, in their order.
#[derive(Default)]
struct Graph {
    records: Vec<Value>,
    states: Vec<Value>,
    commit: u32,
    writes: Vec<&'static str>,
    answers: Vec<(&'static str, u16, &'static str)>,
}

impl Graph {
    fn head(&self) -> String {
        format!("c{}", self.commit)
    }
    fn reply(&mut self, headers: &str, request: &Value) -> (u16, String) {
        let query = request["query"].as_str().unwrap();
        if let Some(&(name, status, body)) = self.answers.first() {
            if query.contains(name) {
                self.answers.remove(0);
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
            let answer = json!({"graph_commit_id": request["snapshot"],
                "row_count": rows.len(), "rows": rows});
            return (200, answer.to_string());
        }
        if !headers.contains(&format!("omnigraph-if-graph-commit: {head}\r\n")) {
            return (412, "{}".into());
        }
        let row = request["params"].clone();
        let (name, table) = if query.contains("insert MemoryRecord") {
            ("record", &mut self.records)
        } else {
            ("state", &mut self.states)
        };
        table.retain(|r| (&r["slug"], &r["kind"]) != (&row["slug"], &row["kind"]));
        table.push(row);
        self.writes.push(name);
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

/// A session against `graph`; the server thread ends with the test process.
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

fn record(kind: &str, slug: &str, content: &str, source: [&str; 3], actor: &str) -> Value {
    json!({"project":"plangraph","kind":kind,"slug":slug,"content":content,"version":1,
        "sourceType":source[0],"sourcePath":source[1],"sourceHash":source[2],
        "actor":actor,"relationsJson":"[]"})
}

/// A state as released versions store it: the server's commit object alone.
fn state(kind: &str, slug: &str, superseded: bool) -> Value {
    let receipt = json!({"graph_commit_id":"released","created_at":1,
        "graph_manifest_version":1});
    json!({"project":"plangraph","kind":kind,"slug":slug,
        "receiptJson":receipt.to_string(),"superseded":superseded})
}

const NOTES: [&str; 3] = ["file", "notes.md", "h1"];

fn recall(memory: &mut Memory<Http>, history: &str) -> String {
    let args = [
        "recall",
        "--scope",
        "project",
        "--project",
        "plangraph",
        "--history",
        history,
    ]
    .map(String::from);
    adapters::cli(memory, &crate::http::capabilities(), &args, "")
        .unwrap()
        .to_string()
}

#[test]
fn released_facts_are_recalled_as_before() {
    let file = [
        "claude-auto-memory",
        "-srv-code-plangraph:test-first.md",
        "abcd",
    ];
    let graph = Arc::new(Mutex::new(Graph {
        records: vec![
            record(
                "Decision",
                "use-rust",
                "Use Rust for tools.",
                NOTES,
                "builder",
            ),
            record("Rule", "test-first", "Test first.", file, "scanner@a"),
            record(
                "Decision",
                "use-rust-rev-abcdefgh",
                "Use shell.",
                NOTES,
                "builder",
            ),
        ],
        states: vec![
            state("Decision", "use-rust", false),
            state("Rule", "test-first", false),
            state("Decision", "use-rust-rev-abcdefgh", true),
        ],
        ..Graph::default()
    }));
    let mut memory = session(&graph);
    // What main answered for these rows before this change. Compared as values: the order of the
    // keys follows the serde_json features of the crates built along with this one.
    let current = concat!(
        r#"{"graph_commit":"c0","retained_blocked":[],"saved":["#,
        r#"{"actor":"builder","content":"Use Rust for tools.","kind":"Decision","project":"plangraph","relations":[],"slug":"use-rust","source":{"hash":"h1","path":"notes.md","type":"file"},"version":1},"#,
        r#"{"actor":"scanner@a","content":"Test first.","kind":"Rule","project":"plangraph","relations":[],"slug":"test-first","source":{"hash":"abcd","path":"-srv-code-plangraph:test-first.md","type":"claude-auto-memory"},"version":1}"#,
        r#"],"stale":false"#,
    );
    let history = r#","superseded":[{"actor":"builder","content":"Use shell.","kind":"Decision","project":"plangraph","relations":[],"slug":"use-rust-rev-abcdefgh","source":{"hash":"h1","path":"notes.md","type":"file"},"version":1}]"#;
    let value = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    let without = recall(&mut memory, "false");
    assert_eq!(value(&without), value(&format!("{current}}}")));
    let with = recall(&mut memory, "true");
    assert_eq!(value(&with), value(&format!("{current}{history}}}")));
}

fn graph(records: Vec<Value>, states: Vec<Value>) -> Arc<Mutex<Graph>> {
    Arc::new(Mutex::new(Graph {
        records,
        states,
        ..Graph::default()
    }))
}

fn remember(
    memory: &mut Memory<Http>,
    kind: &str,
    slug: &str,
    content: &str,
    actor: &str,
) -> Result<Value, String> {
    let body = json!({"version":1,"project":"plangraph","kind":kind,"slug":slug,
        "content":content,"source":{"type":NOTES[0],"path":NOTES[1],"hash":NOTES[2]},
        "actor":actor,"relations":[]});
    let args = ["remember", "--scope", "project", "--project", "plangraph"].map(String::from);
    let caps = crate::http::capabilities();
    adapters::cli(memory, &caps, &args, &body.to_string())
}

/// Saved slugs and the unfinished names of one recall.
fn listed(memory: &mut Memory<Http>) -> (Vec<String>, Value) {
    let out: Value = serde_json::from_str(&recall(memory, "false")).unwrap();
    let saved = out["saved"].as_array().unwrap().iter();
    let slugs = saved.map(|f| f["slug"].as_str().unwrap().to_owned());
    (slugs.collect(), out["unfinished"].clone())
}

#[test]
fn one_unfinished_record_closes_only_its_own_key() {
    let graph = graph(
        vec![
            record("Decision", "use-rust", "Use Rust.", NOTES, "builder"),
            record("Rule", "use-rust", "Format it.", NOTES, "builder"),
        ],
        vec![state("Rule", "use-rust", false)],
    );
    let mut memory = session(&graph);
    let unfinished = json!(["Decision/use-rust"]);
    assert_eq!(listed(&mut memory), (vec!["use-rust".into()], unfinished));
    // Other content or another actor: refused before the Rule would become history.
    for (content, actor) in [("Use Go.", "builder"), ("Use Rust.", "other")] {
        let refused = remember(&mut memory, "Decision", "use-rust", content, actor);
        assert_eq!(refused, Err("unfinished record use-rust".into()));
    }
    assert!(graph.lock().unwrap().writes.is_empty());
    remember(&mut memory, "Rule", "good", "Good.", "builder").unwrap();
    graph.lock().unwrap().writes.clear();
    remember(&mut memory, "Rule", "use-rust", "Format it.", "builder").unwrap();
    assert!(graph.lock().unwrap().writes.is_empty());
    // The identical remember writes states only: the Rule becomes history, then
    // the missing state. The record is not written again.
    remember(&mut memory, "Decision", "use-rust", "Use Rust.", "builder").unwrap();
    assert_eq!(graph.lock().unwrap().writes, ["state", "state"]);
    assert_eq!(listed(&mut memory).1, Value::Null);
}

#[test]
fn a_record_without_an_actor_is_written_again_never_given_a_state_alone() {
    for stored in [json!(""), Value::Null] {
        for actor in ["builder", ""] {
            let mut unnamed = record("Rule", "good", "Good.", NOTES, "");
            unnamed["actor"] = stored.clone();
            let graph = graph(vec![unnamed], vec![]);
            let mut memory = session(&graph);
            remember(&mut memory, "Rule", "good", "Good.", actor).unwrap();
            assert_eq!(graph.lock().unwrap().writes, ["record", "state"]);
            assert_eq!(graph.lock().unwrap().records[0]["actor"], actor);
            assert_eq!(listed(&mut memory), (vec!["good".into()], Value::Null));
        }
    }
}

#[test]
fn an_unreadable_state_or_row_is_named_and_left_as_it_is() {
    let mut broken = state("Rule", "bad-state", false);
    broken["receiptJson"] = json!("{}");
    let mut old = record("Rule", "old-row", "Good.", NOTES, "builder");
    old["version"] = Value::Null;
    let records = vec![
        record("Rule", "bad-state", "Good.", NOTES, "builder"),
        old,
        record("Rule", "good", "Good.", NOTES, "builder"),
        record("Rule", "leaked", &secret(), NOTES, "builder"),
    ];
    let states = vec![
        broken,
        state("Rule", "good", false),
        state("Rule", "leaked", false),
    ];
    let graph = graph(records, states);
    let mut memory = session(&graph);
    let unfinished = json!(["Rule/bad-state", "Rule/old-row"]);
    assert_eq!(listed(&mut memory), (vec!["good".into()], unfinished));
    // The row that reads as a secret is left out and named by its key only.
    let out = recall(&mut memory, "false");
    assert!(out.contains("\"left_out\":[\"Rule/leaked\"]"));
    assert!(!out.contains(&secret()));
    let refused = remember(&mut memory, "Rule", "leaked", "Fine.", "builder");
    assert_eq!(refused, Err(HELD.into()));
    for slug in ["bad-state", "old-row"] {
        let refused = remember(&mut memory, "Rule", slug, "Good.", "builder");
        assert_eq!(refused, Err(format!("unfinished record {slug}")));
    }
    assert!(graph.lock().unwrap().writes.is_empty());
    let orphan = state("Rule", "orphan", false);
    graph.lock().unwrap().states.push(orphan);
    assert!(remember(&mut memory, "Rule", "good", "Good.", "builder").is_err());
}

#[test]
fn an_update_stopped_at_its_history_copy_is_finished_by_the_retry() {
    let graph = graph(
        vec![record("Rule", "good", "Old.", NOTES, "builder")],
        vec![state("Rule", "good", false)],
    );
    graph.lock().unwrap().answers = vec![("saveMemoryState", 412, "{}")];
    let mut memory = session(&graph);
    assert!(remember(&mut memory, "Rule", "good", "New.", "builder").is_err());
    assert_ne!(listed(&mut memory).1, Value::Null);
    remember(&mut memory, "Rule", "good", "New.", "builder").unwrap();
    let out: Value = serde_json::from_str(&recall(&mut memory, "true")).unwrap();
    assert_eq!(out["saved"][0]["content"], "New.");
    assert_eq!(out["superseded"][0]["content"], "Old.");
    assert_eq!(out["unfinished"], Value::Null);
}

fn file(name: &str, body: &str) -> (String, Vec<u8>) {
    let text = format!("---\nname: n\nmetadata:\n  type: feedback\n---\n{body}\n");
    (name.into(), text.into_bytes())
}

/// The path `og-memory sync` takes for one memory directory.
fn import(memory: &mut Memory<Http>, files: &[(String, Vec<u8>)], dry_run: bool) -> Vec<Entry> {
    let caps = crate::http::capabilities();
    let plan = Plan {
        project: "plangraph",
        actor: "scanner@a",
        source_prefix: "-srv-code-plangraph",
    };
    let candidates = prepare(&caps, &plan, files);
    apply(memory, &caps, &plan, candidates, dry_run)
}

fn reasons(entries: &[Entry]) -> Vec<Option<&str>> {
    entries.iter().map(|e| e.reason.as_deref()).collect()
}

#[test]
fn a_failed_state_write_blocks_only_its_file_and_heals_on_the_next_run() {
    let graph = graph(vec![], vec![]);
    graph.lock().unwrap().answers = vec![("saveMemoryState", 412, "{}")];
    let mut memory = session(&graph);
    let files = [file("a.md", "First rule."), file("b.md", "Second rule.")];
    let first = import(&mut memory, &files, false);
    assert_eq!(
        reasons(&first),
        [
            Some("PartialPublication { commit: \"c1\", cause: Conflict } (write-state: http-412)"),
            None
        ]
    );
    assert!(first[0].transport_failure());
    // A dry run answers as the write would.
    let other = [file("a.md", "Changed rule.")];
    for dry_run in [true, false] {
        let entries = import(&mut memory, &other, dry_run);
        assert_eq!(reasons(&entries), [Some("unfinished record a")]);
    }
    assert_eq!(
        import(&mut memory, &files, true)[0].status,
        Status::WouldWrite
    );
    let second = import(&mut memory, &files, false);
    assert_eq!(
        second.iter().map(|e| e.status).collect::<Vec<_>>(),
        [Status::Verified, Status::Duplicate]
    );
}

fn secret() -> String {
    format!("{}{}", "sk-", "privatevalue123")
}

const HELD: &str = "record left out: the check refuses the record at this slug";

#[test]
fn a_held_row_is_left_out_whole_and_the_others_are_read() {
    let value = secret();
    let graph = graph(
        vec![
            record("Rule", "leaked", &format!("key {value}"), NOTES, "builder"),
            record("Decision", &value, "Plain.", NOTES, "builder"),
            record("Rule", "good", "Good.", NOTES, "builder"),
        ],
        vec![
            state("Rule", "leaked", false),
            state("Decision", &value, false),
            state("Rule", "good", false),
        ],
    );
    let mut memory = session(&graph);
    let out: Value = serde_json::from_str(&recall(&mut memory, "false")).unwrap();
    assert_eq!(out["saved"].as_array().unwrap().len(), 1);
    // A key that reads as a secret is never shown; the other is named by its key.
    let left = json!(["Rule/leaked", "one record with a key that cannot be shown"]);
    assert_eq!(out["left_out"], left);
    assert!(!out.to_string().contains(&value));
    assert_eq!(memory.left_out(), Some(2));
    // Under any kind, a write at a left-out slug is refused with one fixed text.
    for kind in ["Rule", "Decision"] {
        let refused = remember(&mut memory, kind, "leaked", "Fine.", "builder");
        assert_eq!(refused, Err(HELD.into()));
    }
    let refused = remember(&mut memory, "Rule", &value, "Fine.", "builder").unwrap_err();
    assert!(!refused.contains(&value));
    // Another key writes and imports as usual, in dry run as in replace.
    remember(&mut memory, "Rule", "other", "Other.", "builder").unwrap();
    let files = [file("fresh.md", "Fresh rule.")];
    assert_eq!(reasons(&import(&mut memory, &files, true)), [None]);
    assert_eq!(reasons(&import(&mut memory, &files, false)), [None]);
    assert_eq!(listed(&mut memory).0, ["good", "other", "fresh"]);
}

#[test]
fn a_write_at_a_left_out_slug_is_refused_before_every_shortcut_and_write() {
    let graph = graph(
        vec![
            record("Rule", "leaked", "password=hunter", NOTES, "builder"),
            record("Decision", "good", "Good.", NOTES, "builder"),
        ],
        vec![
            state("Rule", "leaked", false),
            state("Decision", "good", false),
        ],
    );
    let mut memory = session(&graph);
    // The same kind would be a replacement, and another kind could not tell.
    for (kind, content) in [("Rule", "Other."), ("Decision", "Other.")] {
        let refused = remember(&mut memory, kind, "leaked", content, "builder");
        assert_eq!(refused, Err(HELD.into()), "{kind}");
    }
    for dry_run in [true, false] {
        let files = [file("leaked.md", "Other rule.")];
        assert_eq!(reasons(&import(&mut memory, &files, dry_run)), [Some(HELD)]);
    }
    assert!(graph.lock().unwrap().writes.is_empty());
}

#[test]
fn a_secret_shaped_row_with_another_fault_still_fails_the_whole_read() {
    let value = secret();
    for fault in ["version", "hash"] {
        let mut bad = record("Rule", "leaked", &value, NOTES, "builder");
        match fault {
            "version" => bad["version"] = Value::Null,
            _ => bad["sourceHash"] = json!(""),
        }
        let graph = graph(
            vec![bad, record("Rule", "good", "Good.", NOTES, "builder")],
            vec![state("Rule", "leaked", false), state("Rule", "good", false)],
        );
        let mut memory = session(&graph);
        let args = ["recall", "--scope", "project", "--project", "plangraph"].map(String::from);
        let caps = crate::http::capabilities();
        assert!(
            adapters::cli(&mut memory, &caps, &args, "").is_err(),
            "{fault}"
        );
    }
}

#[path = "http_failure_tests.rs"]
mod failure;
