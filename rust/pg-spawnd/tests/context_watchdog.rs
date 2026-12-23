//! The context watchdog through the installed command, with a scripted `claude` and `ssh`.
#![cfg(target_os = "linux")]

use serde_json::json;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const SID: &str = "11111111-1111-1111-1111-111111111111";

/// An executable stub.
fn script(dir: &Path, name: &str, body: &str) {
    pg_worker_core::executable_test_support::write_executable(
        dir.join(name),
        format!("#!/bin/sh\n{body}\n"),
    );
}

/// A made-up computer: one ready session at the hard cap and one other host.
fn site(root: &Path) {
    for dir in [
        "bin",
        "ops",
        "state/launch",
        "guard",
        "claude/daemon",
        "claude/projects/p",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let bin = root.join("bin");
    script(&bin, "claude", r#"[ "$1" = agents ] && cat "$AGENTS""#);
    script(&bin, "ssh", "exit 255");
    script(&bin, "handoff-check", "exit 0");
    let write = |path: &str, text: String| fs::write(root.join(path), text).unwrap();
    write("ops/required-roles.json", "[]".into());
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
    let spec = json!({"model": "sonnet", "effort": "high", "prompt_file": "brief.md", "cwd": root});
    write("state/launch/build.json", spec.to_string());
    write("handoff.md", "# handoff\n".into());
    write("handoff.card.md", "# card\n".into());
    let marker =
        json!({"session_id": SID, "handoff": root.join("handoff.md"), "cwd": root, "ts": 2000.0});
    write(&format!("guard/{SID}.ready.json"), marker.to_string());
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
    assert!(text.contains("build-0001: RECYCLE (ctx 310k"), "{text}");
    assert!(!root.join("state/inbox/L0.md").exists());

    // Without the marker nothing is launched: the applied passes show the outage alone.
    fs::remove_file(root.join(format!("guard/{SID}.ready.json"))).unwrap();
    for _ in 0..2 {
        let applied = watchdog(root, &["--apply"]);
        assert_eq!(applied.status.code(), Some(0), "{applied:?}");
    }
    let inbox = fs::read_to_string(root.join("state/inbox/L0.md")).unwrap();
    assert_eq!(
        inbox.lines().filter(|l| l.contains("box-b")).count(),
        1,
        "{inbox}"
    );

    script(&root.join("bin"), "claude", "exit 1");
    assert_eq!(watchdog(root, &["--apply"]).status.code(), Some(1));
}
