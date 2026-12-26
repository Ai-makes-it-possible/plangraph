#![cfg(unix)]

#[path = "session_compaction/rearming.rs"]
mod rearming;

use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture {
    directory: tempfile::TempDir,
    record: PathBuf,
    reader: PathBuf,
}

/// Return the current epoch second for a launch record.
fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

impl Fixture {
    /// Install a private launch record and a reader fixture with the real reader's wire shape.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let record = root.join("launch.json");
        let reader = root.join("reader");
        pg_worker_core::executable_test_support::write_private_executable(
            &reader,
            concat!(
                "#!/bin/sh\n",
                "[ \"$#\" = 4 ] && [ \"$1\" = context-usage ] && ",
                "[ \"$2\" = \"$FIXTURE_TRANSCRIPT\" ] && [ \"$3\" = --compactions ] || exit 2\n",
                "printf '%s' \"$4\" > \"$FIXTURE_CURSOR_ARG\"\n",
                "printf '%s' \"$FIXTURE_USAGE\"\n"
            ),
        );
        fs::write(
            root.join("fixture.json"),
            json!({
                "off": true, "handoff": 180000, "hard": 220000, "compaction_record": record
            })
            .to_string(),
        )
        .unwrap();
        Self {
            directory,
            record,
            reader,
        }
    }

    /// Publish the time and files of the session being tested.
    fn launch(&self, start: Value) {
        fs::write(&self.record, json!({
            "session_id":"fixture", "started_at": start,
            "prompt_file": self.path().join("brief.md"), "state_file": self.path().join("state.md"),
            "handoff": self.path().join("predecessor.ready-snapshot.md"),
            "compaction_limits":{"max_compactions":5, "max_age_s":86400},
        }).to_string()).unwrap();
    }

    /// The fixture's isolated state and home root.
    fn path(&self) -> &Path {
        self.directory.path()
    }

    /// Call the actual hook binary with one Claude event and return its wire response.
    fn wire(&self, event: &str, source: &str, usage: Value) -> Vec<u8> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pg-hook"))
            .arg("session-compaction")
            .arg(self.path())
            .env("HOME", self.path())
            .env("XDG_STATE_HOME", self.path())
            .env("PLANGRAPH_TEST_FLEET_SPAWND", &self.reader)
            .env("FIXTURE_USAGE", usage.to_string())
            .env("FIXTURE_TRANSCRIPT", self.path().join("transcript.jsonl"))
            .env("FIXTURE_CURSOR_ARG", self.path().join("cursor-arg.json"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(
            child.stdin.take().unwrap(),
            &json!({
                "hook_event_name":event, "source":source, "session_id":"fixture",
                "cwd": self.path(), "transcript_path": self.path().join("transcript.jsonl"),
            }),
        )
        .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        output.stdout
    }

    /// Decode the hook's single response.
    fn call(&self, event: &str, source: &str, usage: Value) -> Option<String> {
        let output = self.wire(event, source, usage);
        if output.is_empty() {
            return None;
        }
        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(result["hookSpecificOutput"]["hookEventName"], event);
        Some(
            result["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .into(),
        )
    }
}

/// Compaction count and age independently order handover, with the hard cap still active.
#[test]
fn coordinator_guard_checks_limits_independently() {
    let fixture = Fixture::new();
    let now = epoch();
    let post = |count, fill| fixture.call("PostToolUse", "", json!({"fill": fill, "count": count}));
    fixture.launch(json!(now - 86100));
    assert!(post(4, 219999).is_none());
    let [first, second] = std::thread::scope(|scope| {
        let first = scope.spawn(|| post(5, 10000));
        let second = post(5, 10000);
        [first.join().unwrap(), second]
    });
    assert_ne!(first.is_some(), second.is_some());
    let count = first.or(second).unwrap();
    assert!(count.starts_with("HANDOFF-NOW 5 compactions (limit 5)"));
    assert!(count.contains(" ready <handoff-path>"));
    assert!(!count.contains("predecessor.ready-snapshot.md"));
    assert!(count.contains("handoff-check <card> --log"));
    assert_eq!(count.matches("HANDOFF-NOW").count(), 1);
    assert!(post(5, 10000).is_none());
    fixture.launch(json!(now - 86400));
    assert!(post(0, 10000)
        .unwrap()
        .starts_with("HANDOFF-NOW session age"));
    fixture.launch(json!(now));
    assert!(post(0, 220000)
        .unwrap()
        .starts_with("HARD-CAP ctx=220k >= 220k"));
    assert!(post(0, 220001).is_none());
    assert_eq!(post(5, 220001).unwrap().matches("HARD-CAP").count(), 1);
    assert!(post(5, 220001).is_none());
    assert!(post(0, 190000).is_none());
    assert!(post(0, 220000).unwrap().starts_with("HARD-CAP"));
}

/// Every compact event re-arms orders that are still due on the next tool call.
#[test]
fn coordinator_guard_repeats_pending_orders_after_compaction() {
    for (age, count, fill, order) in [
        (0, 5, 10000, "HANDOFF-NOW 5 compactions"),
        (86400, 0, 10000, "HANDOFF-NOW session age"),
        (0, 0, 220000, "HARD-CAP ctx=220k"),
    ] {
        let fixture = Fixture::new();
        fixture.launch(json!(epoch() - age));
        let post = || fixture.call("PostToolUse", "", json!({"fill":fill,"count":count}));
        assert!(post().unwrap().starts_with(order));
        assert!(post().is_none());
        for _ in 0..2 {
            let lock = pg_worker_core::lockfile::lock_private(
                &fixture.path().join("fixture.compaction.lock"),
                std::time::Duration::from_secs(1),
            )
            .unwrap();
            assert!(fixture
                .call("SessionStart", "compact", Value::Null)
                .is_some());
            drop(lock);
            assert!(post().unwrap().starts_with(order), "expected {order}");
            assert!(post().is_none());
        }
    }
}

/// A clean read and a later compaction preserve diagnostics already delivered.
#[test]
fn coordinator_guard_remembers_intermittent_diagnostics() {
    let fixture = Fixture::new();
    fixture.launch(json!(epoch()));
    let post = |usage| fixture.call("PostToolUse", "", usage);
    let partial =
        json!({"fill":1,"count_lower_bound":0,"count_error":"incomplete transcript record"});
    let clean = json!({"fill":1,"count":0});
    assert!(post(partial.clone())
        .unwrap()
        .contains("incomplete transcript record"));
    assert!(post(clean.clone()).is_none());
    assert!(post(partial.clone()).is_none());
    assert!(post(clean).is_none());
    assert!(fixture
        .call("SessionStart", "compact", Value::Null)
        .is_some());
    assert!(post(partial).is_none());
}

/// Unknown evidence remains visible, even if the other limit is enough to act.
#[test]
fn coordinator_guard_names_unknown_inputs() {
    let fixture = Fixture::new();
    fixture.launch(Value::Null);
    let usage = json!({"fill": 190000, "count_error": "malformed transcript record"});
    let context = fixture.call("PostToolUse", "", usage.clone()).unwrap();
    assert!(context.contains("Compaction count unavailable: malformed transcript record"));
    assert!(context.contains("Session start time"));
    assert!(!context.contains("HANDOFF-NOW"));
    assert!(fixture.call("PostToolUse", "", usage).is_none());
    let context = fixture
        .call(
            "PostToolUse",
            "",
            json!({"count_lower_bound": 5, "count_error":"transcript scan still in progress",
            "count_gap":"skipped 1 malformed and 0 oversized transcript rows"}),
        )
        .unwrap();
    assert!(context.starts_with("HANDOFF-NOW 5 compactions"));
    assert!(context.contains("Context fill or hard cap unavailable"));
    assert!(context.contains("Compaction count may be low: skipped 1 malformed"));
    assert!(context.contains("transcript scan still in progress"));
}

/// The hook sends the persisted cursor, including scanner state it does not interpret.
#[test]
fn coordinator_guard_round_trips_reader_cursor() {
    let fixture = Fixture::new();
    fixture.launch(json!(epoch()));
    let read = |name| {
        serde_json::from_slice::<Value>(&fs::read(fixture.path().join(name)).unwrap()).unwrap()
    };
    let cursor = json!({"offset": 33554432, "count": 4, "discarding": true});
    let next = json!({"offset": 33555000, "count": 5, "discarding": false});
    let first = fixture.call(
        "PostToolUse",
        "",
        json!({"fill":1,"count":4,"cursor":cursor}),
    );
    assert!(first.is_none());
    assert_eq!(read("cursor-arg.json"), Value::Null);
    assert_eq!(read("fixture.compaction-scan.json"), cursor);
    let second = fixture.call("PostToolUse", "", json!({"fill":1,"count":5,"cursor":next}));
    assert!(second.unwrap().starts_with("HANDOFF-NOW"));
    assert_eq!(read("cursor-arg.json"), cursor);
    assert_eq!(read("fixture.compaction-scan.json"), next);
}

/// A direct operator turn suppresses handover, and expiration re-arms the notice.
#[test]
fn coordinator_guard_honors_operator_attendance() {
    let fixture = Fixture::new();
    fixture.launch(json!(epoch() - 86400));
    let transcript = fixture.path().join("transcript.jsonl");
    let post = || fixture.call("PostToolUse", "", json!({"fill":220000,"count":5}));
    let launch = operator_row("sdk", 0);
    let usage = json!({"type":"assistant", "message":{"usage":{"input_tokens":220000}}});
    fs::write(&transcript, format!("{launch}\n{usage}\n")).unwrap();
    assert!(post().unwrap().starts_with("HARD-CAP"));
    let warning = fixture.path().join("autoos/ctx-guard/fixture.json");
    let original_warning = fs::read(&warning).unwrap();
    let notices = fixture.path().join("fixture.compaction-notice.json");
    let original_notices = fs::read(&notices).unwrap();
    let marker = fixture
        .path()
        .join("autoos/ctx-guard/fixture.attended.json");
    let mut notification = operator_row("typed", 0);
    notification["message"]["content"] = json!("<system-reminder> automated notice");
    fs::write(&transcript, format!("{launch}\n{notification}\n{usage}\n")).unwrap();
    assert!(post().is_none());
    assert!(!marker.exists());
    let typed = operator_row("typed", 0);
    fs::write(&transcript, format!("{launch}\n{typed}\n{usage}\n")).unwrap();
    assert!(post().is_none());
    assert!(marker.is_file());
    assert_eq!(fs::read(&warning).unwrap(), original_warning);
    assert_eq!(fs::read(&notices).unwrap(), original_notices);
    let old = operator_row("typed", 1801);
    fs::write(&transcript, format!("{launch}\n{old}\n{usage}\n")).unwrap();
    assert!(post().unwrap().starts_with("HARD-CAP"));
    assert!(!marker.exists());
}

/// Produce a user row with explicit human provenance and a timestamp.
fn operator_row(source: &str, age: u64) -> Value {
    json!({
        "type":"user", "promptSource":source, "turnOrigin":"human", "origin":{"kind":"human"},
        "message":{"role":"user", "content":"Operator order"},
        "timestamp":chrono::DateTime::from_timestamp((epoch() - age) as i64, 0).unwrap().to_rfc3339(),
    })
}

/// The bounded tail keeps its first full row and skips a row cut by the window.
#[test]
fn coordinator_guard_reads_attendance_at_the_tail_boundary() {
    const WINDOW: usize = 1024 * 1024;
    let fixture = Fixture::new();
    fixture.launch(json!(epoch() - 86400));
    let transcript = fixture.path().join("transcript.jsonl");
    let lease = fixture
        .path()
        .join("autoos/ctx-guard/fixture.attended.json");
    let launch = operator_row("typed", 0);
    let turn = format!("{}\n", operator_row("typed", 0));
    let pad = |width| format!("{{\"pad\":\"{}\"}}\n", "x".repeat(width));
    let suffix = format!("{turn}{}", pad(WINDOW - turn.len() - pad(0).len()));
    assert_eq!(suffix.len(), WINDOW);
    let post = || fixture.call("PostToolUse", "", json!({"fill":1,"count":0}));
    fs::write(&transcript, format!("{launch}\n{suffix}")).unwrap();
    assert!(post().is_none());
    assert!(
        lease.is_file(),
        "operator row starts exactly at the tail boundary"
    );
    fs::write(&transcript, format!("{launch}\n{suffix}{{}}\n")).unwrap();
    assert!(post().unwrap().starts_with("HANDOFF-NOW session age"));
    assert!(!lease.exists(), "a cut operator row cannot renew the lease");
    fs::write(&transcript, format!("{launch}\n{}{turn}", pad(WINDOW))).unwrap();
    assert!(post().is_none());
    assert!(
        lease.is_file(),
        "a complete turn after a cut row renews the lease"
    );
}

/// Compact events reload the current orders and bound both files independently.
#[test]
fn coordinator_recovers_brief_and_now_on_each_compaction() {
    let fixture = Fixture::new();
    fixture.launch(json!(1));
    let brief = fixture.path().join("brief.md");
    let state = fixture.path().join("state.md");
    fs::write(&brief, format!("Brief order\n{}", "💡".repeat(4000))).unwrap();
    fs::write(
        &state,
        "## History\nold\n~~~md\n## Now\nexample\n~~~\n## Now\nFirst order\n### Detail\nkeep\n## After\nignore",
    )
    .unwrap();
    let start = |source| fixture.call("SessionStart", source, Value::Null);
    assert!(start("startup").is_none());
    let first = start("compact").unwrap();
    assert!(first.contains("brief.md") && first.contains("state.md"));
    assert!(
        first.contains("Brief order") && first.contains("First order") && first.contains("Detail")
    );
    assert!(!first.contains("ignore") && !first.contains("History") && !first.contains("example"));
    assert!(first.contains("[truncated]") && first.len() < 8000);
    fs::write(&state, "## Now\nNext order\n").unwrap();
    assert!(start("compact").unwrap().contains("Next order"));
    fs::remove_file(&brief).unwrap();
    let missing = start("compact").unwrap();
    assert!(missing.contains("brief.md") && missing.contains("unavailable"));
    assert!(missing.contains("Next order"));
}

/// Both large sources fit the serialized output budget, including JSON escapes.
#[test]
fn coordinator_recovery_bounds_the_whole_hook_response() {
    let fixture = Fixture::new();
    fixture.launch(json!(1));
    fs::write(
        fixture.path().join("brief.md"),
        format!("Brief order\n{}", "x".repeat(14000)),
    )
    .unwrap();
    fs::write(
        fixture.path().join("state.md"),
        format!("## Now\nNow order\n{}", "\"\\\t".repeat(5000)),
    )
    .unwrap();
    let wire = fixture.wire("SessionStart", "compact", Value::Null);
    assert!(wire.len() < 10000, "{} bytes", wire.len());
    let response: Value = serde_json::from_slice(&wire).unwrap();
    let context = response["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(context.contains("Brief order") && context.contains("Now order"));
    assert_eq!(context.matches("[truncated]").count(), 2);
    fs::write(
        fixture.path().join("state.md"),
        format!("## History\n{}\n## Now\nLate order\n", "x".repeat(65536)),
    )
    .unwrap();
    let late = fixture
        .call("SessionStart", "compact", Value::Null)
        .unwrap();
    assert!(late.contains("Now heading not found in the first 64 KiB"));
    assert!(late.contains("state.md"));
}
