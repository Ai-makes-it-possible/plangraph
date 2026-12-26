//! The restart pass through the installed command, with scripted `systemd-run` and `tmux`.
#![cfg(target_os = "linux")]

use serde_json::json;
use std::{fs, path::Path, process::Command};

const SID: &str = "11111111-1111-1111-1111-111111111111";

/// Run the installed command on the made-up computer.
fn revive(root: &Path) -> String {
    run(root, 0)
}

/// Run one applying pass and require its exit code.
fn run(root: &Path, code: i32) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env_clear()
        .env("HOME", root)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("PLANGRAPH_FLEET_OPS", root.join("ops"))
        .env("ROUTING_STATE_DIR", root.join("routing"))
        .env("REVIVE_STATE", root.join("revive"))
        .env("CLAUDE_CONFIG_DIR", root.join("claude"))
        .env("PLANGRAPH_PROC_ROOT", root.join("proc"))
        .env("FLEET_LOCAL_HOST", "box-a")
        .env("CALLS", root.join("calls"))
        .args(["session-lifecycle", "revive", "--apply"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// Two passes on a computer whose required role has a restart record and no session.
#[test]
fn the_installed_command_resumes_a_dead_required_role_in_its_own_scope() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    for dir in ["bin", "ops", "claude/projects/p", "proc", "routing/launch"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let write = |path: &str, text: String| fs::write(root.join(path), text).unwrap();
    for (name, body) in [
        ("systemd-run", r#"echo "systemd-run $*" >> "$CALLS""#),
        (
            "tmux",
            r#"echo "tmux $*" >> "$CALLS"; [ "$1" = display-message ] && echo 0; true"#,
        ),
    ] {
        pg_worker_core::executable_test_support::write_executable(
            root.join("bin").join(name),
            format!("#!/bin/sh\n{body}\n"),
        );
    }
    write("ops/required-roles.json", json!(["build"]).to_string());
    write("proc/uptime", "90000 1\n".into());
    write("proc/meminfo", "MemAvailable: 8000000 kB\n".into());
    let record = json!({"session_id": SID, "session_name": "build-0001", "cwd": root});
    write("routing/launch/build.json", record.to_string());
    write(
        &format!("claude/projects/p/{SID}.jsonl"),
        "{\"type\":\"assistant\"}\n".into(),
    );

    let first = revive(root);
    assert!(first.contains("ENDED build"), "{first}");
    assert!(!root.join("calls").exists());
    let second = revive(root);
    assert!(second.contains("START build build-0001"), "{second}");
    let calls = fs::read_to_string(root.join("calls")).unwrap();
    let start = format!(
        "systemd-run --user --scope --quiet --collect tmux new-session -d -s build-0001 -c {} \
         systemd-run --user --scope --quiet --collect -- {}/.local/bin/claude --resume {SID}",
        root.display(),
        root.display()
    );
    assert!(calls.starts_with(&start), "{start}\n{calls}");
    revive(root);
    let again = fs::read_to_string(root.join("calls")).unwrap();
    assert_eq!(again.matches("new-session").count(), 1, "{again}");
}

/// Without its list of roles the pass fails, and says so once although it runs every minute.
#[test]
fn a_missing_role_list_is_alerted_once() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    for dir in ["ops", "claude", "proc"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let inbox = root.join("routing/inbox/L0.md");
    let alerts = || {
        fs::read_to_string(&inbox)
            .unwrap()
            .matches("revive: ")
            .count()
    };

    run(root, 1);
    run(root, 1);
    assert_eq!(alerts(), 1);

    let list = root.join("ops/required-roles.json");
    fs::write(&list, "[]").unwrap();
    run(root, 0);
    fs::remove_file(&list).unwrap();
    run(root, 1);
    assert_eq!(alerts(), 2);
}
