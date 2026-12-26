//! The context watchdog through the installed command, with a scripted `claude` and `ssh`.
#![cfg(target_os = "linux")]

use serde_json::json;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const SID: &str = "11111111-1111-1111-1111-111111111111";

/// An executable stub.
fn script(dir: &Path, name: &str, body: &str) {
    pg_worker_core::executable_test_support::write_executable(
        dir.join(name),
        format!("#!/bin/sh\n{body}\n"),
    );
}

/// A made-up computer: one session at the hard cap without a launch record, one other host.
fn site(root: &Path) {
    for dir in ["bin", "ops", "claude/daemon", "claude/projects/p"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let bin = root.join("bin");
    script(&bin, "claude", r#"[ "$1" = agents ] && cat "$AGENTS""#);
    script(&bin, "ssh", "exit 255");
    let write = |path: &str, text: String| fs::write(root.join(path), text).unwrap();
    let hosts =
        json!({"hosts": [{"name": "box-a", "ssh": "box-a"}, {"name": "box-b", "ssh": "box-b"}]});
    write("ops/fleet-launch-policy.json", hosts.to_string());
    let agents = json!([{"sessionId": SID, "id": "11111111", "name": "build-0001",
        "kind": "background", "state": "working", "startedAt": 1_000_000, "cwd": root}]);
    write("agents.json", agents.to_string());
    let workers = json!({"workers": {"w": {"pid": std::process::id(), "sessionId": SID}}});
    write("claude/daemon/roster.json", workers.to_string());
    let turn = json!({"type": "assistant", "message": {"usage": {"input_tokens": 310_000}}});
    write(
        &format!("claude/projects/p/{SID}.jsonl"),
        format!("{turn}\n"),
    );
}

/// Run the installed command on the made-up computer.
fn watchdog(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env_clear()
        .env("HOME", root)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("PLANGRAPH_FLEET_OPS", root.join("ops"))
        .env("ROUTING_STATE_DIR", root.join("state"))
        .env("AUTOOS_CTX_STATE", root.join("guard"))
        .env("CLAUDE_CONFIG_DIR", root.join("claude"))
        .env("FLEET_LOCAL_HOST", "box-a")
        .env("AGENTS", root.join("agents.json"))
        .args(["session-lifecycle", "context-watchdog"])
        .args(args)
        .output()
        .unwrap()
}

/// Exit codes through the installed binary.
#[test]
fn an_unreachable_host_leaves_the_pass_at_exit_0_and_a_local_fault_fails_it() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    site(root);

    let dry = watchdog(root, &[]);
    let text = String::from_utf8_lossy(&dry.stdout);
    assert_eq!(dry.status.code(), Some(0), "{dry:?}");
    assert!(
        text.contains("hosts unknown") && text.contains("box-b"),
        "{text}"
    );
    assert!(
        text.contains("build-0001: ALERT (ctx 310k, no launch spec) [dry-run]"),
        "{text}"
    );
    assert!(!root.join("state/inbox/L0.md").exists());

    for _ in 0..2 {
        let applied = watchdog(root, &["--apply"]);
        assert_eq!(applied.status.code(), Some(0), "{applied:?}");
    }
    let inbox = fs::read_to_string(root.join("state/inbox/L0.md")).unwrap();
    for told in ["host box-b", "build-0001:"] {
        assert_eq!(
            inbox.lines().filter(|l| l.contains(told)).count(),
            1,
            "{inbox}"
        );
    }

    // A daemon roster that is no roster is a local fault, not a fleet of dead sessions.
    let roster = root.join("claude/daemon/roster.json");
    let workers = fs::read(&roster).unwrap();
    fs::write(&roster, "{torn").unwrap();
    assert_eq!(watchdog(root, &["--apply"]).status.code(), Some(1));
    fs::write(&roster, workers).unwrap();

    script(&root.join("bin"), "claude", "exit 1");
    assert_eq!(watchdog(root, &["--apply"]).status.code(), Some(1));
}

/// A retained warning triggers the idle alert after the operator's lease expires.
#[test]
fn hard_cap_idle_alert_resumes_when_attendance_expires() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    site(root);
    fs::create_dir_all(root.join("guard")).unwrap();
    fs::create_dir_all(root.join("state/launch")).unwrap();
    fs::write(root.join("state/launch/build.json"), "{}").unwrap();
    let now = SystemTime::now();
    let warning_time = now - Duration::from_secs(3600);
    fs::File::open(root.join(format!("claude/projects/p/{SID}.jsonl")))
        .unwrap()
        .set_modified(warning_time)
        .unwrap();
    let epoch = |time: SystemTime| time.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let warning = root.join(format!("guard/{SID}.json"));
    let lease = root.join(format!("guard/{SID}.attended.json"));
    let data = json!({"level":"hard","ctx":310000,"ts":epoch(warning_time)}).to_string();
    fs::write(&warning, &data).unwrap();
    fs::write(&lease, json!({"until":epoch(now) + 60}).to_string()).unwrap();
    let active = watchdog(root, &[]);
    assert_eq!(active.status.code(), Some(0), "{active:?}");
    assert!(String::from_utf8_lossy(&active.stdout).contains("attended window active"));
    fs::write(&lease, json!({"until":epoch(now) - 1}).to_string()).unwrap();
    let expired = watchdog(root, &["--apply"]);
    assert_eq!(expired.status.code(), Some(0), "{expired:?}");
    let inbox = fs::read_to_string(root.join("state/inbox/L0.md")).unwrap();
    assert!(
        inbox.contains("after HARD-CAP, no fresh handoff (ready marker missing)"),
        "{inbox}"
    );
    assert_eq!(fs::read_to_string(warning).unwrap(), data);
}

/// The answer of the other computer, as the installed command reads it.
#[test]
fn a_bad_answer_of_another_computer_is_unknown_and_a_missing_ops_directory_fails() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    site(root);
    let write = |path: &str, text: String| fs::write(root.join(path), text).unwrap();
    let answer = |rows: &str| {
        script(&root.join("bin"), "ssh", &format!("echo '{rows}'"));
        let out = watchdog(root, &[]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let text = answer("[]");
    assert!(!text.contains("hosts unknown"), "{text}");
    let text = answer("[null]");
    assert!(text.contains("hosts unknown"), "{text}");
    let hosts = json!({"hosts": [{"name": "box-a", "ssh": "box-a"}, {"name": "box-b"}]});
    write("ops/fleet-launch-policy.json", hosts.to_string());
    let text = answer("[]");
    assert!(text.contains("hosts unknown"), "{text}");

    // Without the ops directory no host would be read; a dry run tells nobody.
    fs::remove_dir_all(root.join("ops")).unwrap();
    assert_eq!(watchdog(root, &[]).status.code(), Some(1));
    assert!(!root.join("state/inbox/L0.md").exists());
    assert_eq!(watchdog(root, &["--apply"]).status.code(), Some(1));
    let inbox = fs::read_to_string(root.join("state/inbox/L0.md")).unwrap();
    assert!(inbox.contains("fleet ops directory"), "{inbox}");
}

/// Without roster and daemon, here and there, old background records are reported one by one,
/// both computers stay known and the ready session is due for its successor.
#[test]
fn old_records_without_a_daemon_are_reported_and_the_ready_session_is_recycled() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    site(root);
    fs::remove_file(root.join("claude/daemon/roster.json")).unwrap();
    for dir in ["proc", "guard", "state/launch"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let write = |path: &str, text: String| fs::write(root.join(path), text).unwrap();
    let old = json!({"sessionId": "629df451-0000-0000-0000-000000000000", "name": "build-0009",
        "kind": "background", "state": "blocked"});
    let ready = json!({"sessionId": SID, "name": "build-0001", "kind": "interactive",
        "status": "idle", "pid": std::process::id()});
    write("agents.json", json!([ready, old]).to_string());
    write("state/launch/build.json", json!({"model": "m"}).to_string());
    write(
        &format!("guard/{SID}.ready.json"),
        json!({"session_id": SID, "handoff": root.join("handoff.md")}).to_string(),
    );
    let remote = json!([{"sessionId": "77770000-1", "name": "other-0001", "state": "blocked"}]);
    script(
        &root.join("bin"),
        "ssh",
        &format!("printf '%s\\n@@plangraph-daemon\\n1\\nnone\\n' '{remote}'"),
    );

    let out = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env_clear()
        .env("HOME", root)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("PLANGRAPH_FLEET_OPS", root.join("ops"))
        .env("ROUTING_STATE_DIR", root.join("state"))
        .env("AUTOOS_CTX_STATE", root.join("guard"))
        .env("CLAUDE_CONFIG_DIR", root.join("claude"))
        .env("FLEET_LOCAL_HOST", "box-a")
        .env("PLANGRAPH_PROC_ROOT", root.join("proc"))
        .env("AGENTS", root.join("agents.json"))
        .args(["session-lifecycle", "context-watchdog"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    for line in [
        "build-0009: record 629df451 has no worker (no daemon roster, no daemon running): counted as ended",
        "box-b other-0001: record 77770000 has no worker there: counted as ended",
        "build-0001: RECYCLE (ready handoff) [dry-run]",
    ] {
        assert!(text.lines().any(|l| l == line), "{line}\n{text}");
    }
    assert!(!text.contains("hosts unknown"), "{text}");
}
