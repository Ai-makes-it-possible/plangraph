use pg_spawnd::claude_finish::{finish_reason, refresh};

const REAL: &str = include_str!("../../worker-core/tests/fixtures/claude/claude-text-run.jsonl");

fn without_result(stream: &str) -> String {
    stream
        .lines()
        .filter(|line| !line.contains("\"type\":\"result\""))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_finished_successful_stream_gives_end_turn() {
    assert_eq!(finish_reason(REAL), Some("end_turn"));
}

#[test]
fn a_stream_cut_before_its_result_stays_unset() {
    assert_eq!(finish_reason(&without_result(REAL)), None);
}

#[test]
fn an_error_result_stays_unset() {
    let broken = REAL.replace("\"is_error\":false", "\"is_error\":true");
    assert_eq!(finish_reason(&broken), None);
    let failed = REAL.replace(
        "\"subtype\":\"success\"",
        "\"subtype\":\"error_during_execution\"",
    );
    assert_eq!(finish_reason(&failed), None);
}

#[test]
fn a_max_tokens_stop_stays_unset() {
    let cut = REAL.replace(
        "\"stop_reason\":\"end_turn\"",
        "\"stop_reason\":\"max_tokens\"",
    );
    assert_eq!(finish_reason(&cut), None);
}

#[test]
fn a_missing_stop_reason_stays_unset() {
    let none = REAL.replace("\"stop_reason\":\"end_turn\"", "\"stop_reason\":null");
    assert_eq!(finish_reason(&none), None);
}

#[test]
fn a_result_that_disagrees_with_the_last_message_stays_unset() {
    let mut seen = false;
    let mixed: Vec<String> = REAL
        .lines()
        .map(|line| {
            if line.contains("\"type\":\"result\"") && !seen {
                seen = true;
                line.replace("\"stop_reason\":\"end_turn\"", "\"stop_reason\":\"stop\"")
            } else {
                line.to_owned()
            }
        })
        .collect();
    assert_eq!(finish_reason(&mixed.join("\n")), None);
}

#[test]
fn an_interrupted_terminal_reason_stays_unset() {
    let stopped = REAL.replace(
        "\"terminal_reason\":\"completed\"",
        "\"terminal_reason\":\"aborted\"",
    );
    assert_eq!(finish_reason(&stopped), None);
}

#[test]
fn text_that_only_says_end_turn_is_no_witness() {
    assert_eq!(
        finish_reason(
            "{\"type\":\"assistant\",\"message\":{\"content\":\"stop_reason end_turn\"}}"
        ),
        None
    );
}

/// The shape the spawner keeps: no partial messages, the reason only on the result.
const STORED: &str = concat!(
    "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-sonnet-5-6\"}\n",
    "{\"type\":\"assistant\",\"message\":{\"content\":[],\"stop_reason\":null}}\n",
    "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"stop_reason\":\"end_turn\",\"terminal_reason\":\"completed\",\"result\":\"VERDICT: PASS\"}\n",
    "{\"type\":\"system\",\"subtype\":\"status\"}\n"
);

#[test]
fn a_stored_stream_without_partial_messages_gives_end_turn() {
    assert_eq!(finish_reason(STORED), Some("end_turn"));
}

#[test]
fn a_message_after_the_result_or_a_safety_stop_stays_unset() {
    let later = format!(
        "{STORED}{{\"type\":\"assistant\",\"message\":{{\"content\":[],\"stop_reason\":null}}}}\n"
    );
    assert_eq!(finish_reason(&later), None);
    let refused = STORED.replace(
        "\"is_error\":false",
        "\"is_error\":false,\"safety_stops\":1",
    );
    assert_eq!(finish_reason(&refused), None);
    let disagree = STORED.replace(
        "\"content\":[],\"stop_reason\":null",
        "\"content\":[],\"stop_reason\":\"max_tokens\"",
    );
    assert_eq!(finish_reason(&disagree), None);
}

fn store(stream: Option<&str>, edit: impl Fn(&mut serde_json::Value)) -> tempfile::TempDir {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().join("runs/run-aaaa");
    std::fs::create_dir_all(&dir).unwrap();
    let mut record = serde_json::json!({
        "run_id": "run-aaaa", "role": "review", "status": "completed", "exit_code": 0,
        "item_key": "plangraph:X", "given_writer_families": ["gpt"],
        "chosen_leg": {"harness": "claude", "model": "claude-sonnet-5-6"},
        "stdout_tail": "VERDICT: PASS", "head_sha": "abc",
        "events": [{"event": "claude_stream_rendered", "raw": "claude-stream.jsonl", "stop_reason": "end_turn"}],
        "completion": {"run_id": "run-aaaa", "head_sha": "abc"}
    });
    edit(&mut record);
    std::fs::write(dir.join("record.json"), record.to_string()).unwrap();
    if let Some(stream) = stream {
        std::fs::write(dir.join("claude-stream.jsonl"), stream).unwrap();
    }
    state
}

fn record_of(state: &tempfile::TempDir) -> serde_json::Value {
    let text = std::fs::read_to_string(state.path().join("runs/run-aaaa/record.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_dry_pass_names_the_run_and_changes_nothing() {
    let state = store(Some(STORED), |_| {});
    let before = record_of(&state);
    let rows = refresh(state.path(), &[], false);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].action, "would set end_turn");
    assert_eq!(record_of(&state), before);
}

#[test]
fn an_applied_pass_sets_only_the_finish_reason_and_one_event() {
    let state = store(Some(STORED), |_| {});
    let before = record_of(&state);
    assert_eq!(refresh(state.path(), &[], true)[0].action, "set end_turn");
    let mut after = record_of(&state);
    assert_eq!(after["finish_reason"], "end_turn");
    assert_eq!(after["completion"]["finish_reason"], "end_turn");
    assert_eq!(after["events"].as_array().unwrap().len(), 2);
    after.as_object_mut().unwrap().remove("finish_reason");
    after["completion"]
        .as_object_mut()
        .unwrap()
        .remove("finish_reason");
    after["events"].as_array_mut().unwrap().pop();
    assert_eq!(after, before);
    assert!(refresh(state.path(), &[], true)[0]
        .action
        .starts_with("skip: finish_reason already set"));
}

#[test]
fn a_run_without_proof_in_its_own_stream_is_left_alone() {
    type Edit = Box<dyn Fn(&mut serde_json::Value)>;
    let cases: Vec<(&str, Option<&str>, Edit)> = vec![
        ("no stream", None, Box::new(|_| {})),
        (
            "cut stream",
            Some(&STORED[..STORED.len() - 230]),
            Box::new(|_| {}),
        ),
        (
            "other harness",
            Some(STORED),
            Box::new(|r| r["chosen_leg"]["harness"] = "opencode".into()),
        ),
        (
            "no render event",
            Some(STORED),
            Box::new(|r| r["events"] = serde_json::json!([])),
        ),
        (
            "foreign run id",
            Some(STORED),
            Box::new(|r| r["run_id"] = "run-bbbb".into()),
        ),
        (
            "failed run",
            Some(STORED),
            Box::new(|r| r["status"] = "failed".into()),
        ),
    ];
    for (name, stream, edit) in cases {
        let state = store(stream, edit);
        let before = record_of(&state);
        let row = &refresh(state.path(), &[], true)[0];
        assert!(row.action.starts_with("skip"), "{name}: {}", row.action);
        assert_eq!(record_of(&state), before, "{name}");
    }
}

#[test]
fn a_linked_stream_is_never_read() {
    let state = store(None, |_| {});
    let outside = state.path().join("outside.jsonl");
    std::fs::write(&outside, STORED).unwrap();
    std::os::unix::fs::symlink(
        &outside,
        state.path().join("runs/run-aaaa/claude-stream.jsonl"),
    )
    .unwrap();
    let row = &refresh(state.path(), &[], true)[0];
    assert!(row.action.contains("linked"), "{}", row.action);
    assert!(record_of(&state)["finish_reason"].is_null());
}
