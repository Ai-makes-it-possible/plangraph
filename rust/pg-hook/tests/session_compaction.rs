#![cfg(unix)]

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

impl Fixture {
    /// Install a private launch record and a reader fixture with the real reader's wire shape.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let record = root.join("launch.json");
        let reader = root.join("reader");
        pg_worker_core::executable_test_support::write_private_executable(
            &reader,
            "#!/bin/sh\nprintf '%s' \"$FIXTURE_USAGE\"\n",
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
            "handoff": "handoff.md",
            "compaction_limits":{"max_compactions":5, "max_age_s":86400},
        }).to_string()).unwrap();
    }

    /// The fixture's isolated state and home root.
    fn path(&self) -> &Path {
        self.directory.path()
    }

    /// Call the actual hook binary with one Claude event and decode its single response.
    fn call(&self, event: &str, source: &str, usage: Value) -> Option<String> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pg-hook"))
            .arg("session-compaction")
            .arg(self.path())
            .env("HOME", self.path())
            .env("XDG_STATE_HOME", self.path())
            .env("PLANGRAPH_TEST_FLEET_SPAWND", &self.reader)
            .env("FIXTURE_USAGE", usage.to_string())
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
        if output.stdout.is_empty() {
            return None;
        }
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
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
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let post = |count, fill| fixture.call("PostToolUse", "", json!({"fill": fill, "count": count}));
    fixture.launch(json!(now - 86100));
    assert!(post(4, 219999).is_none());
    let count = post(5, 10000).unwrap();
    assert!(count.starts_with("HANDOFF-NOW 5 compactions (limit 5)"));
    assert!(count.contains(" ready handoff.md"));
    assert!(count.contains("handoff-check <card> --log"));
    assert_eq!(count.matches("HANDOFF-NOW").count(), 1);
    assert_eq!(post(5, 10000).unwrap(), count);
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
    assert!(post(0, 190000).is_none());
    assert!(post(0, 220000).unwrap().starts_with("HARD-CAP"));
}

/// Unknown evidence remains visible, even if the other limit is enough to act.
#[test]
fn coordinator_guard_names_unknown_inputs() {
    let fixture = Fixture::new();
    fixture.launch(Value::Null);
    let usage = json!({"fill": 190000, "count_error": "malformed transcript record"});
    let context = fixture.call("PostToolUse", "", usage).unwrap();
    assert!(context.contains("Compaction count unavailable: malformed transcript record"));
    assert!(context.contains("Session start time"));
    assert!(!context.contains("HANDOFF-NOW"));
    let context = fixture
        .call("PostToolUse", "", json!({"count": 5}))
        .unwrap();
    assert!(context.starts_with("HANDOFF-NOW 5 compactions"));
    assert!(context.contains("Context fill or hard cap unavailable"));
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
