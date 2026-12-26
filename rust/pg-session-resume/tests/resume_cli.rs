#![cfg(target_os = "linux")]
//! The installed command drives a private writer from an existing stop through claim and acknowledgement.

mod common;

use pg_session_resume::host::Host;
use pg_session_resume::record::Record;
use pg_session_resume::system::System;
use pg_worker_core::executable_test_support::write_ready_executable;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// Deliver a prompt through the real tick and wait for a recoverable wrapper receipt.
#[test]
fn tick_resumes_the_original_opencode_handle_with_exact_prompt() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let cwd = root.join("lane-a");
    let pr = root.join("pr");
    let launch = root.join("launch/sessions");
    for path in [&cwd, &pr, &launch] {
        fs::create_dir_all(path).unwrap();
    }
    let head = common::init_git(&cwd);
    let out = root.join("prompt-seen");
    let supervisor = System {
        proc_root: "/proc".into(),
        exit_wait_ms: 0,
        log_file: root.join("session-lifecycle.log"),
        log_failed: false,
    };
    let record = Record {
        path: launch.join("writer.json"),
        value: json!({
            "session_name":"writer", "agent":"opencode", "opencode_session":"original",
            "lane":"lane-a", "cwd":cwd, "state":"stopped", "stopped_ts":1, "ts":1,
            "resume":{"handle":"original", "head":head, "worktree":supervisor.worktree_id(&cwd),
                "launch_ts":1, "round":0, "stopped_ts":1}
        }),
    };
    record.save().unwrap();
    let program = root.join("opencode");
    write_ready_executable(
        &program,
        "#!/bin/sh\ntest \"$3\" = original || exit 5\nprintf '%s' \"$5\" > \"$FIXTURE_PROMPT\"\n",
    );
    fs::write(pr.join("lane-a.status"), format!("HEAD: {head}\n")).unwrap();
    fs::write(
        pr.join("lane-a.findings.0000000001.head"),
        format!("{head}\n"),
    )
    .unwrap();
    let prompt = "--help is a prompt here.\r\n\n";
    fs::write(pr.join("lane-a.findings.0000000001.txt"), prompt).unwrap();
    let tick = || {
        let result = Command::new(env!("CARGO_BIN_EXE_pg-session-resume"))
            .args(["tick", "--resume-min-available-mib", "1", "--state"])
            .arg(root)
            .arg("--pr-dir")
            .arg(&pr)
            .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
            .env("FIXTURE_PROMPT", &out)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    };
    let read = |path: &Path| serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap();
    tick();
    let claim = read(&record.path)["resume"]["claim"]["id"]
        .as_str()
        .map(str::to_owned)
        .expect("first tick must reserve a claim");
    let sidecar = root
        .join("launch/resume-claims")
        .join(format!("{claim}.json"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if sidecar.is_file() && !read(&sidecar)["exit"].is_null() {
            break;
        }
        assert!(Instant::now() < deadline, "wrapper never recorded exit");
        std::thread::sleep(Duration::from_millis(5));
    }
    tick();
    assert_eq!(fs::read_to_string(out).unwrap(), prompt);
    let running = read(&record.path);
    assert_eq!(running["state"], "running");
    assert_eq!(running["resume"]["round"], 1);
    assert_eq!(running["resume"]["handle"], "original");
    assert_eq!(read(&pr.join("lane-a.resume.json"))["state"], "running");
}

/// Filesystem errors taking the tick lock must fail instead of pretending to contend.
#[test]
fn tick_reports_lock_io_failure() {
    let fixture = tempfile::tempdir().unwrap();
    let launch = fixture.path().join("launch");
    fs::create_dir_all(launch.join("pg-session-resume.lock")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pg-session-resume"))
        .args(["tick", "--state"])
        .arg(fixture.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("tick-lock-io"));
}
