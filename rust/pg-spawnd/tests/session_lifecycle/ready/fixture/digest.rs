//! Synthetic predecessor processes and the environment-cleared startup digest driver.

use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Output, Stdio},
};

/// Install the actual digest entry point and seed the outgoing and decoy transcripts.
pub(super) fn prepare(case: &str, root: &Path, outgoing: &str) {
    let write = |path: &str, value: Value| fs::write(root.join(path), value.to_string()).unwrap();
    if case.starts_with("digest-daemon") {
        fs::hard_link(std::env::current_exe().unwrap(), root.join("digest-driver")).unwrap();
        pg_worker_core::executable_test_support::write_executable(
            root.join("plangraph"),
            r#"#!/bin/sh
if [ "$1" = resume-digest ]; then
  FIXTURE_RUN_DIGEST=1 exec ./digest-driver --exact ready::handover::daemon_prompt_digest_uses_the_predecessor_without_client_environment --nocapture
fi
"#,
        );
        let records = root.join(".local/state/routing/launch/sessions");
        fs::create_dir_all(&records).unwrap();
        for (name, id) in [("build-0002", outgoing), ("build-0008", "decoy")] {
            fs::write(
                records.join(format!("{name}.json")),
                json!({"session_name":name,"session_id":id}).to_string(),
            )
            .unwrap();
        }
        let queued = json!({"type":"queue-operation","operation":"enqueue",
            "timestamp":"2026-02-01T00:00:00Z",
            "content":"<cross-session-message from=\"fixture\">queued for the verified predecessor</cross-session-message>"});
        let projects = digest_projects(case);
        let log = root.join(format!("{projects}/{outgoing}.jsonl"));
        fs::write(log, format!("{queued}\n")).unwrap();
        let mut late = queued;
        late["content"] = json!("<cross-session-message from=\"fixture\">late order during predecessor shutdown</cross-session-message>");
        fs::write(root.join("daemon-late-order"), format!("{late}\n")).unwrap();
        write(
            &format!("{projects}/decoy.jsonl"),
            json!({"type":"assistant",
            "message":{"id":"decoy-turn","content":[{"type":"text","text":"decoy turn"}]}}),
        );
    }
}

/// Use a non-default transcript root only for the daemon environment regression.
pub(super) fn digest_projects(case: &str) -> &'static str {
    if case == "digest-daemon-custom" {
        "custom claude/projects/work"
    } else {
        ".claude/projects/work"
    }
}

/// Attach a disposable process to the outgoing session.
pub(super) fn digest_worker(case: &str, root: &Path, row: &mut Value, id: &str) -> Option<Child> {
    if !case.starts_with("digest-daemon") {
        return None;
    }
    let mut worker = Command::new("/bin/sleep")
        .arg("60")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = worker.id();
    row["pid"] = json!(pid);
    row["id"] = json!("11111111");
    let roster = root
        .join(digest_projects(case))
        .join("../../daemon/roster.json");
    if case != "digest-daemon-interactive" {
        fs::create_dir_all(roster.parent().unwrap()).unwrap();
        fs::write(
            &roster,
            json!({"workers":{"11111111":{"pid":pid,"sessionId":id}}}).to_string(),
        )
        .unwrap();
    }
    fs::write(root.join("daemon-worker"), format!("{pid}\n")).unwrap();
    if matches!(case, "digest-daemon-delayed" | "digest-daemon-interactive") {
        return Some(worker);
    }
    let exited = root.join("daemon-worker-exited");
    std::thread::spawn(move || {
        worker.wait().unwrap();
        let _ = fs::write(exited, "");
    });
    None
}

/// Run the bound startup command with the daemon's empty environment.
pub(in super::super) fn daemon_digest(root: &Path) -> String {
    let command = fs::read_to_string(root.join("daemon-command")).unwrap();
    let out = Command::new("/bin/sh")
        .env_clear()
        .env("HOME", root)
        .env("PATH", root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CEILING_DIRECTORIES", root.parent().unwrap())
        .current_dir(root)
        .args(["-c", command.trim()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// Keep the process alive through the launcher's deadline, then simulate its later exit.
pub(super) fn run_ready(
    command: &mut Command,
    case: &str,
    root: &Path,
    worker: Option<Child>,
) -> Output {
    if case == "digest-daemon-custom" {
        command.env("CLAUDE_CONFIG_DIR", "custom claude");
    }
    let out = command.output().unwrap();
    if let Some(mut worker) = worker {
        fs::write(root.join("daemon-still-live-digest"), daemon_digest(root)).unwrap();
        worker.kill().unwrap();
        worker.wait().unwrap();
        if case == "digest-daemon-delayed" {
            fs::write(root.join("daemon-still-mapped-digest"), daemon_digest(root)).unwrap();
            fs::write(root.join(".claude/daemon/roster.json"), r#"{"workers":{}}"#).unwrap();
        }
    }
    out
}
