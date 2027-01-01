use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

#[path = "common/spawnd_env.rs"]
mod spawnd_env;
#[path = "../../test_support/python.rs"]
mod test_python;

use spawnd_env::spawnd_binary as context_spawnd;

/// Run the guard with the test-built transcript reader and an isolated search path.
fn post_tool_hook(state: &Path, rows: &str) -> String {
    post_tool_hook_using(state, rows, &context_spawnd(), false)
}

fn post_tool_hook_using(state: &Path, rows: &str, reader: &Path, strict: bool) -> String {
    let transcript = state.join("transcript.jsonl");
    let hook = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/hooks/context_guard.py");
    std::fs::write(&transcript, rows).unwrap();
    let mut child = test_python::command()
        .arg(&hook)
        .current_dir(state)
        .env("PATH", state)
        .env("HOME", state)
        .env("USERPROFILE", state)
        .env("XDG_STATE_HOME", state)
        .env("AUTOOS_CTX_HANDOFF", "270000")
        .env("AUTOOS_CTX_HARD", "300000")
        .env_remove("AUTOOS_CTX_HANDOFF_PATH")
        .env("AUTOOS_HANDOFF_CHECK", state.join("missing-checker"))
        .env("PLANGRAPH_TEST_FLEET_SPAWND", reader)
        .env(
            "PLANGRAPH_GUARD_FAIL_CLOSED",
            if strict { "1" } else { "0" },
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = serde_json::json!({
        "hook_event_name": "PostToolUse",
        "transcript_path": transcript,
        "session_id": "fixture",
        "cwd": state,
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[cfg(unix)]
#[test]
fn fixround_unavailable_context_reader_stays_optional_in_strict_hook_mode() {
    let state = tempfile::tempdir().unwrap();
    for (name, contents) in [
        ("missing", None),
        ("failed", Some("#!/bin/sh\nexit 1\n")),
        ("empty", Some("#!/bin/sh\nexit 0\n")),
        ("malformed", Some("#!/bin/sh\nprintf invalid\n")),
        ("timeout", Some("#!/bin/sh\nexec /bin/sleep 10\n")),
    ] {
        let reader = state.path().join(name);
        if let Some(contents) = contents {
            pg_worker_core::executable_test_support::write_private_executable(&reader, contents);
        }
        assert!(
            post_tool_hook_using(state.path(), "", &reader, true).is_empty(),
            "{name}"
        );
    }
}

/// Exercise the guard entry point without agent metadata in the hook payload.
#[test]
fn post_tool_context_ignores_sidechain_usage() {
    let state = tempfile::tempdir().unwrap();
    let sidechain =
        r#"{"type":"assistant","isSidechain":true,"message":{"usage":{"input_tokens":390000}}}"#;
    let main = r#"{"type":"assistant","isSidechain":false,"message":{"usage":{"input_tokens":300000,"cache_read_input_tokens":9000,"cache_creation_input_tokens":1000}}}"#;
    assert_eq!(post_tool_hook(state.path(), sidechain), "");
    assert!(
        post_tool_hook(state.path(), &format!("{main}\n{sidechain}")).contains("HARD-CAP ctx=310k")
    );
}

/// The ready checker may be missing when PostToolUse emits its handoff guidance.
#[test]
fn post_tool_context_emits_handoff_without_the_ready_checker() {
    let state = tempfile::tempdir().unwrap();
    let row = r#"{"type":"assistant","message":{"usage":{"input_tokens":280000}}}"#;
    let output = post_tool_hook(state.path(), row);
    let message: serde_json::Value = serde_json::from_str(&output).unwrap();
    let context = message["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(context.starts_with("HANDOFF-NOW ctx=280k >= 270k:"));
    assert!(context.contains(" ready <handoff-path>"));
    assert!(!state
        .path()
        .join("autoos/ctx-guard/fixture.ready.json")
        .exists());
}

/// A transcript record older than the bounded tail cannot supply the fill.
#[test]
fn context_usage_only_reads_the_bounded_tail() {
    let state = tempfile::tempdir().unwrap();
    let transcript = state.path().join("transcript.jsonl");
    let main = r#"{"type":"assistant","message":{"usage":{"input_tokens":310000}}}"#;
    let invalid = r#"{"type":"assistant","message":{"usage":{"input_tokens":true}}}"#;
    let read = |rows: &str| {
        std::fs::write(&transcript, rows).unwrap();
        let output = Command::new(context_spawnd())
            .arg("context-usage")
            .arg(&transcript)
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice::<Option<u64>>(&output.stdout).unwrap()
    };
    assert_eq!(read(&format!("{main}\n{invalid}")), Some(310000));
    let padding = " ".repeat(256 * 1024);
    assert_eq!(read(&format!("{main}\n{padding}\n{invalid}")), None);
}

#[cfg(unix)]
#[test]
fn context_usage_returns_null_promptly_for_a_fifo() {
    use std::{ffi::CString, time::Duration};

    let state = tempfile::tempdir().unwrap();
    let fifo = state.path().join("transcript");
    let path = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: the path is NUL-terminated and lives through this call.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);

    let mut command = Command::new(context_spawnd());
    command.arg("context-usage").arg(&fifo);
    let output = pg_worker_core::host_command::output(&mut command, Duration::from_secs(2))
        .expect("context usage should return before the FIFO has a writer");
    assert_eq!(output, b"null");
}

#[test]
fn fix_bhxe_context_guard_prefers_the_archived_daemon() {
    const FIXTURE: &str = "PG_CONTEXT_ARCHIVE_DAEMON_FIXTURE";
    if let Some(expected) = std::env::var_os(FIXTURE) {
        assert_eq!(context_spawnd(), std::path::PathBuf::from(expected));
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let archived = temp.path().join("pg-spawnd");
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "fix_bhxe_context_guard_prefers_the_archived_daemon",
        ])
        .env(FIXTURE, &archived)
        .env("NEXTEST_BIN_EXE_pg-spawnd", &archived)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

/// The reader counts complete boundaries across appends, interruptions and rotation.
#[test]
fn coordinating_context_usage_counts_complete_boundaries() {
    use serde_json::{json, Value};
    use std::fs::{self, OpenOptions};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("coordinator.jsonl");
    let boundary = "{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n";
    let read = |cursor: &Value| {
        let out = Command::new(context_spawnd())
            .arg("context-usage")
            .arg(&path)
            .args(["--compactions", &cursor.to_string()])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    fs::write(&path, format!(
        "{}{}{}\n{}\n",
        boundary, boundary.repeat(3),
        json!({"type":"assistant","message":{"usage":{"input_tokens":270000},"content":"compact_boundary"}}),
        json!({"type":"system","subtype":"compact_boundary","isSidechain":true}),
    )).unwrap();
    let before = read(&Value::Null);
    assert_eq!(before["count"], 4);
    assert_eq!(before["fill"], 270000);
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(boundary.trim_end().as_bytes()).unwrap();
    let incomplete = read(&before["cursor"]);
    assert_eq!(incomplete["count"], Value::Null);
    assert_eq!(incomplete["count_error"], "incomplete transcript record");
    file.write_all(b"\n").unwrap();
    let complete = read(&incomplete["cursor"]);
    assert_eq!(complete["count"], 5);
    assert_eq!(read(&complete["cursor"])["count"], 5);
    file.write_all(b"{broken}\n").unwrap();
    let broken = read(&complete["cursor"]);
    assert_eq!(broken["count"], 5);
    assert_eq!(
        broken["count_gap"],
        "skipped 1 malformed and 0 oversized transcript rows"
    );
    file.write_all(boundary.as_bytes()).unwrap();
    let resumed = read(&broken["cursor"]);
    assert_eq!(resumed["count"], 6);
    assert_eq!(resumed["count_gap"], broken["count_gap"]);

    // The row crosses a whole scan budget. Its suffix cannot be counted as a row.
    file.write_all(&vec![b'x'; 33 * 1024 * 1024]).unwrap();
    file.write_all(boundary.as_bytes()).unwrap();
    file.write_all(boundary.as_bytes()).unwrap();
    let draining = read(&resumed["cursor"]);
    assert_eq!(draining["count_error"], "transcript scan still in progress");
    assert_eq!(draining["count_lower_bound"], 6);
    let drained = read(&draining["cursor"]);
    assert_eq!(drained["count"], 7);
    assert_eq!(
        drained["count_gap"],
        "skipped 1 malformed and 1 oversized transcript rows"
    );

    let replacement = temp.path().join("replacement");
    fs::write(&replacement, boundary).unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert_eq!(read(&complete["cursor"])["count"], 1);
    fs::remove_file(path.as_path()).unwrap();
    assert!(read(&complete["cursor"])["count_error"].is_string());
}
