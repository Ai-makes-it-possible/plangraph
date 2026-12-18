#![cfg(unix)]

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// A guard that must finish gets a budget no loaded host exceeds while python starts; only
/// the sleeping guard uses a short one, so "crashed" is never raced against "timed out".
const FINISH_MS: &str = "20000";
const TIMEOUT_MS: &str = "250";

/// Run the live adapter against a guard with isolated incident state.
fn guard_command(root: &Path, guard: &str, script: &Path, millis: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_guard-hook"));
    command
        .args([guard, millis])
        .arg(script)
        .env("FLEET_STATE_DIR", root);
    command
}

/// Invoke a fixture guard that needs no event input.
fn run(root: &Path, guard: &str, script: &Path, millis: &str) -> Output {
    guard_command(root, guard, script, millis)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// A background CI wait passes through the same fail-closed hook as other Bash commands.
#[test]
fn worktree_guard_allows_background_ci_waits() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = root.join("tools/hooks/bash_guard.py");
    let state = tempfile::tempdir().unwrap();
    for command in [
        "plangraph wait ci --pr 42 --deadline 120",
        "gh run watch 42",
        "plangraph wait ci --pr 42 --deadline 120 &",
        "gh run watch 42 &",
    ] {
        let mut child = guard_command(state.path(), "bash", &script, FINISH_MS)
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let event = serde_json::json!({
            "tool_name":"Bash", "cwd":root,
            "tool_input":{"command":command,"run_in_background":true},
        });
        serde_json::to_writer(child.stdin.take().unwrap(), &event).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{command}: {output:?}");
    }
}

/// The installed Bash guard rejects writer waits that scan full process command lines.
#[test]
fn full_command_line_waits_require_file_markers() {
    use std::io::Write;
    let state = tempfile::tempdir().unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/hooks/bash_guard.py");
    let run = |command| {
        let mut child = guard_command(state.path(), "bash", &script, FINISH_MS)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let payload = serde_json::json!({
            "hook_event_name": "PreToolUse", "tool_name": "Bash",
            "tool_input": {"command": command}
        });
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    for command in [
        "while pgrep -f '[c]odex exec'; do :; done",
        "while pgrep --f writer; do :; done",
        "while pgrep --fu writer; do :; done",
        "while pgrep --ful writer; do :; done",
        "until test -s done.json; do env /usr/bin/pgrep --full 'writer'; echo pending; done",
        "while true; do echo \"$(timeout 1 pgrep -af 'writer')\"; done",
        "while true; do sh -c 'pgrep -f writer || echo done'; done",
    ] {
        let result = run(command);
        assert_eq!(result.status.code(), Some(2), "{command}: {result:?}");
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(message.contains("file marker"), "{command}: {message}");
        assert!(
            message.contains("plangraph wait files"),
            "{command}: {message}"
        );
    }
    for command in [
        "plangraph wait files --result done.json --deadline 3600",
        "until test -s done.json; do inotifywait -q -e close_write,moved_to .; done",
        "pgrep -f writer",
        "while pgrep -- --fu; do :; done",
        "while pgrep --filter fixture; do :; done",
        "while true; do echo 'pgrep -f writer'; break; done",
    ] {
        let result = run(command);
        assert!(result.status.success(), "{command}: {result:?}");
    }
}

#[test]
fn effective_settings_block_guard_outages_once_per_incident() {
    for (version, fixture) in [
        (
            "2.1.323",
            include_str!("fixtures/claude-hook-settings/2.1.323.json"),
        ),
        (
            "2.1.329",
            include_str!("fixtures/claude-hook-settings/2.1.329.json"),
        ),
    ] {
        let settings: Value = serde_json::from_str(fixture).unwrap();
        let groups = settings["hooks"]["PreToolUse"].as_array().unwrap();
        for (guard, matcher, script) in [
            ("bash", "Bash", "bash_guard.py"),
            ("context", "", "ctx_guard_session.py"),
        ] {
            let command = format!(
                r#""$HOME/.local/bin/guard-hook" {guard} 5000 "$HOME/.local/share/plangraph/hooks/{script}""#
            );
            let entries: Vec<_> = groups
                .iter()
                .flat_map(|group| {
                    group["hooks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(move |hook| (group, hook))
                })
                .filter(|(_, hook)| hook["command"] == command)
                .collect();
            let [(group, hook)] = entries.as_slice() else {
                panic!("{version}: expected one {guard} registration");
            };
            assert_eq!(group["matcher"], matcher, "{version}: {guard}");
            assert_eq!(hook["type"], "command", "{version}: {guard}");
            assert_eq!(hook["onFailure"], "block", "{version}: {guard}");
            assert!(hook["timeout"].as_u64().unwrap() > 5, "{version}: {guard}");
            let registered_guard = hook["command"]
                .as_str()
                .unwrap()
                .split_ascii_whitespace()
                .nth(1)
                .unwrap();
            assert_incident(registered_guard);
        }
    }
}

fn assert_incident(guard: &str) {
    let state = tempfile::tempdir().unwrap();
    let script = state.path().join("fixture.py");
    for (body, reason, millis) in [
        (None, "guard file unavailable", FINISH_MS),
        (
            Some("raise RuntimeError('private crash')\n"),
            "crashed",
            FINISH_MS,
        ),
        (
            Some("import time; time.sleep(10)\n"),
            "timed out",
            TIMEOUT_MS,
        ),
    ] {
        if let Some(body) = body {
            std::fs::write(&script, body).unwrap();
        }
        let first = run(state.path(), guard, &script, millis);
        let again = run(state.path(), guard, &script, millis);
        assert_eq!(first.status.code(), Some(2));
        assert_eq!(again.status.code(), Some(2));
        assert!(first.stdout.is_empty() && again.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&first.stderr),
            format!("GUARD-OUTAGE {guard} {reason}\n")
        );
        assert!(!String::from_utf8_lossy(&again.stderr).contains("GUARD-OUTAGE"));
        let marker = state.path().join(format!("guard-outages/{guard}.alert"));
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            format!("GUARD-OUTAGE {guard} {reason}\n"),
        );
        let healthy = r#"print('{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"fixture"}}')"#;
        std::fs::write(&script, healthy).unwrap();
        let output = run(state.path(), guard, &script, FINISH_MS);
        assert!(output.status.success());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
                ["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
        assert!(output.stderr.is_empty());
        assert!(!marker.exists());
    }
}

#[test]
fn configured_controller_guard_refuses_a_whole_cargo_suite_at_tool_entry() {
    use std::io::Write;

    let state = tempfile::tempdir().unwrap();
    let mut guard = Command::new(env!("CARGO_BIN_EXE_guard-hook"))
        .args(["bash", FINISH_MS])
        .arg(state.path().join("delegate-must-not-run"))
        .env("FLEET_STATE_DIR", state.path())
        .env(pg_hook::controller::TEST_HOST_ENV, "worker-a")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    guard
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"tool_name":"Bash","tool_input":{"command":"cargo test --workspace"}}"#)
        .unwrap();
    let result = guard.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr)
        .contains("plangraph host-run --host worker-a . cargo test"));
}
