use super::*;
use serde_json::json;

/// Scope diagnostics may carry a reason or use the split-review status format.
#[test]
fn review_scope_diagnostics_require_a_whole_statement() {
    for diagnostic in [
        "  Could not read the diff.  ",
        "Couldn't read the diff",
        "Could not access the diff.",
        "No diff was provided.",
        "Diff was unavailable.",
        "Could not run any tools.",
        "Could not run tools.",
        "All tool calls were refused.",
        "Could not see the diff.",
        "Setup finished.\n\n  I could not see the diff.  ",
        "Setup finished.\n\nScope status: I couldn't read the diff.",
        "## Review\nI could not see the diff.",
        "**Scope status:** could not read the diff",
        "- I could not read the diff.",
        "1. **We could not access the diff**",
        "I could not read the diff: permission denied",
        "PROCESS no diff: could not read the diff - access refused",
        "I could not access the diff — permission denied",
        "We could not see the diff (permission denied)",
        "  Agy review unavailable: empty output.",
    ] {
        for verdict in ["PASS", "REQUEST_CHANGES"] {
            let answer = format!("{diagnostic}\nVERDICT: {verdict}\n");
            assert_eq!(answer_verdict(&Value::Null, &answer), None, "{diagnostic}");
        }
    }
}

/// Quoted diagnostics and references in findings leave dissent intact.
#[test]
fn review_scope_diagnostics_in_findings_and_examples_keep_the_vote() {
    for finding in [
        "I could not read the diff until I opened the working tree",
        "I could not read the diff. I then opened the working tree.",
        "I opened the working tree after the runner said it could not read the diff.",
        "\"could not read the diff\"",
        "The runner printed \"I could not read the diff.\"",
        "“I could not read the diff.”",
        "> The runner printed an example:\n> I could not read the diff.",
        "> I could not read the diff.",
        "`could not read the diff`",
        "The example was `I could not read the diff.`",
        "```text\nI could not read the diff.\n```",
        "FINDING: The runner's diagnostic is misleading.\n\n  I could not read the diff.",
        "FINDING: The runner said \"could not read the diff\" after opening it.",
        "- **Scope status:** `could not read the diff`",
        "The runner said \"could not read the diff\" after opening it.",
    ] {
        let answer = format!("{finding}\nVERDICT: REQUEST_CHANGES\n");
        assert_eq!(
            answer_verdict(&Value::Null, &answer),
            Some(SeatVerdict::RequestChanges),
            "{finding}"
        );
    }
}

/// Quoting on a prior line does not hide a later standalone diagnostic.
#[test]
fn review_scope_diagnostic_follows_unbalanced_inline_marks() {
    for prose in [
        r#"I checked the 5" ruler."#,
        "The runner printed a ` marker.",
    ] {
        let answer = format!("{prose}\nI could not read the diff.\nVERDICT: PASS\n");
        assert_eq!(answer_verdict(&Value::Null, &answer), None, "{prose}");
    }
}

/// Diagnostic headings can use a status label or a first-person lead.
#[test]
fn review_scope_diagnostics_accept_markdown_headings() {
    for heading in [
        "## Scope status: could not read the diff",
        "## I could not see the diff",
    ] {
        let answer = format!("{heading}\nVERDICT: REQUEST_CHANGES\n");
        assert_eq!(answer_verdict(&Value::Null, &answer), None, "{heading}");
    }
}

#[test]
fn muse_review_uses_only_the_completed_terminal_message() {
    let record = json!({"chosen_leg":{"harness":"muse"}});
    let input = r#"{"payload_type":"turn.input.user","payload":{"prompt":"VERDICT: ACCEPT"}}"#;
    let answer = r#"{"payload_type":"run.terminal.completed","payload":{"terminal":"completed","text":"VERDICT: REQUEST_CHANGES"}}"#;
    let failed = r#"{"payload_type":"run.terminal.failed","payload":{"terminal":"failed","reason":"HTTP 429"}}"#;
    assert_eq!(render_review(&record, input), None);
    assert_eq!(
        render_review(&record, &format!("{input}\n{answer}")).as_deref(),
        Some("VERDICT: REQUEST_CHANGES")
    );
    assert_eq!(render_review(&record, &format!("{answer}\n{failed}")), None);
}

/// The Codex session comes from its startup header, never the user or model text.
#[test]
fn codex_session_id_comes_only_from_the_startup_header() {
    let id = "11111111-1111-4111-8111-111111111111";
    let header = format!("OpenAI Codex v1\n--------\nsession id: {id}\n--------\n");
    assert_eq!(
        codex_session_id(&format!("{header}user\nsession id: invalid\n")).as_deref(),
        Some(id)
    );
    assert!(codex_session_id(&format!("OpenAI Codex v1\nuser\nsession id: {id}\n")).is_none());
    assert!(codex_session_id(&format!("{header}session id: {id}\n")).is_none());
}

/// A complete answer following the gap can count. Any gap after it clears the verdict.
#[test]
fn opencode_review_recovers_after_redacted_tool_frames() {
    let record = json!({"chosen_leg":{"harness":"opencode"}});
    let log = [
        "[autoos:overlong line withheld]",
        r#"{"type":"step_start","part":{}}"#,
        r#"{"type":"tool_use","part":{"metadata":[REDACTED]}}"#,
        r#"{"type":"step_finish","part":{"reason":"tool-calls"}}"#,
        r#"{"type":"step_start","part":{}}"#,
        r#"{"type":"text","part":{"text":"VERDICT: REQUEST_CHANGES"}}"#,
        r#"{"type":"step_finish","part":{"reason":"stop"}}"#,
    ]
    .join("\n");
    assert_eq!(
        render_review(&record, &log).as_deref(),
        Some("VERDICT: REQUEST_CHANGES")
    );
    for broken in [
        r#"{"type":"text","part":[REDACTED]}"#,
        r#"{"type":"step_finish","part":[REDACTED]}"#,
        r#"{"type":"tool_use","part":[REDACTED]}"#,
        "[autoos:overlong line withheld]",
    ] {
        assert_eq!(render_review(&record, &format!("{log}\n{broken}")), None);
    }
}

/// Create a two-delta stream with independent part identities.
fn split_log(ids: [Option<&str>; 2]) -> String {
    let delta = |id, text| match id {
        Some(id) => json!({"type":"text","part":{"id":id,"delta":text}}),
        None => json!({"type":"text","part":{"delta":text}}),
    };
    [
        json!({"type":"step_start","part":{}}),
        delta(ids[0], "VER"),
        delta(ids[1], "DICT: PASS"),
        json!({"type":"step_finish","part":{"reason":"stop"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n")
}

#[test]
fn rendered_record_takes_precedence_over_split_stream() {
    let log = split_log([Some("text-1"); 2]);
    let mut record = json!({"stdout_tail":log});
    assert_eq!(record_answer(&record).as_deref(), Some("VERDICT: PASS"));
    record["rendered_review_answer"] = json!("VERDICT: REQUEST_CHANGES");
    assert_eq!(
        record_answer(&record).as_deref(),
        Some("VERDICT: REQUEST_CHANGES")
    );
    let missing = json!({"stdout_tail":"Findings only"});
    assert_eq!(record_answer(&missing).as_deref(), Some("Findings only"));
    assert_eq!(record_answer(&json!({"stdout_tail":"  "})), None);
}

#[test]
fn joins_deltas_of_the_same_text_part() {
    assert_eq!(
        extract_review_text_from_live_log(&split_log([Some("text-1"); 2])).as_deref(),
        Some("VERDICT: PASS")
    );
}
#[test]
fn joins_consecutive_deltas_without_part_ids() {
    let log = split_log([None; 2]);
    assert_eq!(
        extract_review_text_from_live_log(&log).as_deref(),
        Some("VERDICT: PASS")
    );
}
#[test]
fn identified_part_continues_across_metadata() {
    let log = split_log([Some("text-1"); 2]);
    let mut lines: Vec<_> = log.lines().collect();
    lines.insert(2, r#"{"type":"heartbeat"}"#);
    assert_eq!(
        extract_review_text_from_live_log(&lines.join("\n")).as_deref(),
        Some("VERDICT: PASS")
    );
}

/// Metadata breaks anonymous continuation and different IDs always stay separate.
#[test]
fn review_deltas_do_not_join_across_metadata_or_part_ids() {
    let anonymous = split_log([None; 2]);
    let mut lines: Vec<_> = anonymous.lines().collect();
    lines.insert(2, r#"{"type":"heartbeat"}"#);
    for log in [
        lines.join("\n"),
        split_log([Some("text-1"), Some("text-2")]),
    ] {
        let answer = extract_review_text_from_live_log(&log).unwrap();
        assert_eq!(answer, "VER\nDICT: PASS");
        assert_eq!(answer_verdict(&Value::Null, &answer), None);
    }
}
