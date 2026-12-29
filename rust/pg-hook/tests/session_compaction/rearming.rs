use super::{epoch, operator_row, Fixture};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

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

/// When the generation cannot be saved, recovery repeats the pending orders and command.
#[test]
fn compact_reports_pending_orders_when_the_generation_write_fails() {
    let fixture = Fixture::new();
    fixture.launch(json!(epoch() - 86400));
    let initial = fixture
        .call("PostToolUse", "", json!({"fill":1,"count":5}))
        .unwrap();
    assert!(initial.starts_with("HANDOFF-NOW"));
    let (_, ready) = initial.split_once("passes, run ").unwrap();
    let ready = ready.lines().next().unwrap();
    assert!(ready.ends_with(" ready <handoff-path>`."), "{ready}");
    fs::create_dir(fixture.path().join("fixture.compaction-generation.json")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-hook"))
        .args(["session-compaction", fixture.path().to_str().unwrap()])
        .env("HOME", fixture.path())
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
    assert!(context.contains(ready), "{context}");
}

/// Near-window reminders fire once, and recovery reports the pre-summary freshness.
#[test]
fn coordinator_checks_handoff_before_each_summary() {
    let fixture = Fixture::new();
    fixture.launch(json!(epoch()));
    let state = fixture.path().join("state.md");
    let post = |fill| fixture.call("PostToolUse", "", json!({"fill":fill,"count":0}));
    let pre = || fixture.call("PreCompact", "auto", Value::Null);
    let recover = || {
        fixture
            .call("SessionStart", "compact", Value::Null)
            .unwrap()
    };

    assert!(post(152999).is_none());
    assert!(post(153000).unwrap().contains(state.to_str().unwrap()));
    assert!(post(170000).is_none());
    fs::write(&state, "## Now\nFirst order\n").unwrap();
    assert!(pre().is_none());
    let fresh = recover();
    assert!(fresh.starts_with("After compaction, first read"), "{fresh}");
    assert!(fresh.contains("First order"));
    assert!(!fresh.contains("out of date"));

    assert!(post(153000).unwrap().contains("state.md"));
    assert!(pre().is_none());
    fs::write(&state, "## Now\n \n").unwrap();
    let stale = recover();
    assert!(stale.starts_with("Handoff out of date"), "{stale}");
    assert!(stale.contains("before any other work"));
    assert!(stale.contains("Now section is empty"));
    fs::write(&state, "## History\nold\n").unwrap();
    assert!(recover().contains("Now section is missing"));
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

/// Check the fifth boundary and successor reset through the real hook.
#[test]
fn coordinator_orders_handover_on_the_fifth_summary_and_resets_for_the_successor() {
    const ASSISTANT: &str = concat!(
        r#"{"type":"assistant","message":{"usage":{"input_tokens":10000}}}"#,
        "\n"
    );
    const BOUNDARY: &str = concat!(r#"{"type":"system","subtype":"compact_boundary"}"#, "\n");
    let mut fixture = Fixture::new();
    // CI and the fleet test runner supply the real reader. Standalone hook tests
    // can still exercise the hook wire protocol without another Cargo package.
    if let Some(reader) = std::env::var_os("PLANGRAPH_TEST_FLEET_SPAWND") {
        fixture.reader = reader.into();
    }
    fixture.launch(json!(epoch()));
    fs::write(fixture.transcript(), ASSISTANT).unwrap();
    let mut transcript = fs::OpenOptions::new()
        .append(true)
        .open(fixture.transcript())
        .unwrap();
    let post = |fixture: &Fixture, count| {
        fixture.call(
            "PostToolUse",
            "",
            json!({
                "fill": 10000, "count": count, "cursor": {"count": count}
            }),
        )
    };
    for count in 1..=5 {
        assert!(fixture.call("PreCompact", "auto", Value::Null).is_none());
        write!(transcript, "{BOUNDARY}{ASSISTANT}").unwrap();
        assert!(fixture
            .call("SessionStart", "compact", Value::Null)
            .is_some());
        let result = post(&fixture, count);
        if count < 5 {
            assert!(result.is_none(), "{result:?}");
        } else {
            let handoff = result.unwrap();
            assert!(handoff.starts_with("HANDOFF-NOW 5 compactions (limit 5)"));
            let command = handoff
                .split_once("passes, run `")
                .unwrap()
                .1
                .split('`')
                .next()
                .unwrap();
            let argv = shlex::split(command).unwrap();
            assert_eq!(argv.len(), 4);
            assert_eq!(argv[0], "python3");
            assert!(std::path::Path::new(&argv[1]).is_absolute());
            assert!(argv[1].ends_with("/context_guard.py"));
            assert_eq!(argv[2..], ["ready", "<handoff-path>"]);
        }
    }

    fixture.sid = "successor";
    fixture.record = fixture.path().join("successor-launch.json");
    fs::write(
        fixture.path().join("successor.json"),
        json!({"off": true, "handoff": 180000, "hard": 220000, "compaction_record": fixture.record}).to_string(),
    ).unwrap();
    fixture.launch(json!(epoch()));
    fs::write(fixture.transcript(), ASSISTANT).unwrap();
    assert!(post(&fixture, 0).is_none());
    for (sid, count) in [("fixture", 5), ("successor", 0)] {
        let path = fixture.path().join(format!("{sid}.compaction-scan.json"));
        let cursor: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(cursor["count"], count);
    }
}
