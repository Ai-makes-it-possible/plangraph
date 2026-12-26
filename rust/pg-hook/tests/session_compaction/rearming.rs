use super::{epoch, operator_row, Fixture};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

/// An explicitly named output stays distinct from the predecessor's snapshot.
#[test]
fn ready_names_only_the_recorded_destination() {
    let fixture = Fixture::new();
    fixture.launch(json!(epoch()));
    let mut record: Value = serde_json::from_slice(&fs::read(&fixture.record).unwrap()).unwrap();
    record["handoff_path"] = json!("next handoff.md");
    fs::write(&fixture.record, record.to_string()).unwrap();
    let order = fixture
        .call("PostToolUse", "", json!({"fill":1,"count":5}))
        .unwrap();
    assert!(order.contains(" ready 'next handoff.md'"), "{order}");
}

/// Re-announce each latched limit once even if its own evidence is missing.
#[test]
fn compact_repeats_latched_limits_without_fresh_evidence() {
    for (age, count, reason) in [
        (0, 5, "compaction count limit already reached"),
        (86400, 0, "session age limit already reached"),
    ] {
        let fixture = Fixture::new();
        fixture.launch(json!(epoch() - age));
        let initial = fixture
            .call("PostToolUse", "", json!({"fill":1,"count":count}))
            .unwrap();
        assert!(initial.starts_with("HANDOFF-NOW"));
        assert!(fixture
            .call("SessionStart", "compact", Value::Null)
            .is_some());
        fixture.launch(Value::Null);
        let post = || fixture.call("PostToolUse", "", json!({"fill":1}));
        assert!(post()
            .unwrap()
            .starts_with(&format!("HANDOFF-NOW {reason}")));
        assert!(post().is_none());
    }
}

/// Ending attendance re-arms a hard cap even when the first sample has no fill.
#[test]
fn hard_cap_rearms_after_attendance_without_an_immediate_fill() {
    let fixture = Fixture::new();
    fixture.launch(json!(epoch()));
    let transcript = fixture.path().join("transcript.jsonl");
    let launch = operator_row("sdk", 0);
    let at_cap = || fixture.call("PostToolUse", "", json!({"fill":220000,"count":0}));
    fs::write(&transcript, format!("{launch}\n")).unwrap();
    assert!(at_cap().unwrap().starts_with("HARD-CAP"));
    fs::write(
        &transcript,
        format!("{launch}\n{}\n", operator_row("typed", 0)),
    )
    .unwrap();
    assert!(at_cap().is_none());
    fs::write(
        &transcript,
        format!("{launch}\n{}\n", operator_row("typed", 1801)),
    )
    .unwrap();
    let missing = fixture.call("PostToolUse", "", json!({"count":0})).unwrap();
    assert!(missing.contains("Context fill or hard cap unavailable"));
    assert!(at_cap().unwrap().starts_with("HARD-CAP"));
    assert!(at_cap().is_none());
}

/// When the generation cannot be saved, recovery itself repeats the pending orders.
#[test]
fn compact_reports_pending_orders_when_the_generation_write_fails() {
    let fixture = Fixture::new();
    fixture.launch(json!(epoch() - 86400));
    assert!(fixture
        .call("PostToolUse", "", json!({"fill":1,"count":5}))
        .unwrap()
        .starts_with("HANDOFF-NOW"));
    fs::create_dir(fixture.path().join("fixture.compaction-generation.json")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-hook"))
        .args(["session-compaction", fixture.path().to_str().unwrap()])
        .env("XDG_STATE_HOME", fixture.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"{"hook_event_name":"SessionStart","source":"compact","session_id":"fixture"}"#,
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot mark compaction"));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    let context = response["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        context.contains("compaction count limit already reached"),
        "{context}"
    );
    assert!(
        context.contains("session age limit already reached"),
        "{context}"
    );
    assert!(context.contains("Now state"), "{context}");
}
