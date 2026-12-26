mod common;

use common::{rig, write, Rig, HEAD};
use pg_session_resume::lock::Lock;
use serde_json::json;
use std::fs;
use std::process::{Command, Output, Stdio};

/// A producer ready to publish this fixture's prompt.
fn producer(r: &Rig, lane: &str, head: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pg-session-resume"));
    cmd.args(["deliver", "--lane", lane, "--head", head, "--findings"])
        .arg(r._dir.path().join("prompt"))
        .arg("--pr-dir")
        .arg(&r.cfg.pr_dir)
        .arg("--state")
        .arg(r._dir.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// Check that a producer failed with its named diagnostic.
fn refused(output: Output, cause: &str) {
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr
            .lines()
            .any(|line| line == format!("pg-session-resume: {cause}")),
        "{stderr}"
    );
}

/// The producer leaves a reserved head after a prompt-write failure and advances the number.
#[test]
fn deliver_numbers_rounds_and_writes_the_sidecar() {
    let r = rig("writer", json!({}));
    fs::create_dir(r._dir.path().join("launch")).unwrap();
    let _tick = Lock::acquire(&r._dir.path().join("launch/pg-session-resume.lock")).unwrap();
    write(&r, "lane-a.status", &format!("HEAD: {HEAD}\n"));
    let prompt = "Fix café.\r\n\n";
    fs::write(r._dir.path().join("prompt"), prompt).unwrap();
    let blocker = r.cfg.pr_dir.join("lane-a.findings.0000000001.txt.tmp");
    fs::create_dir(&blocker).unwrap();
    refused(
        producer(&r, "lane-a", HEAD).output().unwrap(),
        "findings-publish-io",
    );
    assert_eq!(
        fs::read_to_string(r.cfg.pr_dir.join("lane-a.findings.0000000001.head")).unwrap(),
        format!("{HEAD}\n")
    );
    fs::remove_dir(blocker).unwrap();
    let output = producer(&r, "lane-a", HEAD).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "2");
    assert!(!r.cfg.pr_dir.join("lane-a.findings.0000000001.txt").exists());
    for (extension, bytes) in [("head", format!("{HEAD}\n")), ("txt", prompt.to_owned())] {
        assert_eq!(
            fs::read(
                r.cfg
                    .pr_dir
                    .join(format!("lane-a.findings.0000000002.{extension}"))
            )
            .unwrap(),
            bytes.as_bytes()
        );
    }
}

/// Publishers receive unique rounds and distinguish a busy lock from an I/O error.
#[test]
fn concurrent_producers_never_share_a_round() {
    let r = rig("writer", json!({}));
    write(&r, "lane-a.status", &format!("HEAD: {HEAD}\n"));
    fs::write(r._dir.path().join("prompt"), "Review findings").unwrap();
    let first = producer(&r, "lane-a", HEAD).spawn().unwrap();
    let second = producer(&r, "lane-a", HEAD).spawn().unwrap();
    let mut rounds = [first, second].map(|child| {
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout)
            .unwrap()
            .trim()
            .parse::<u64>()
            .unwrap()
    });
    rounds.sort_unstable();
    assert_eq!(rounds, [1, 2]);
    for round in rounds {
        assert_eq!(
            fs::read_to_string(
                r.cfg
                    .pr_dir
                    .join(format!("lane-a.findings.{round:010}.txt"))
            )
            .unwrap(),
            "Review findings"
        );
        assert_eq!(
            fs::read_to_string(
                r.cfg
                    .pr_dir
                    .join(format!("lane-a.findings.{round:010}.head"))
            )
            .unwrap(),
            format!("{HEAD}\n")
        );
    }
    let path = r.cfg.pr_dir.join("lane-a.findings.lock");
    let lock = Lock::acquire(&path).unwrap();
    refused(
        producer(&r, "lane-a", HEAD).output().unwrap(),
        "findings-lock-busy",
    );
    drop(lock);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    refused(
        producer(&r, "lane-a", HEAD).output().unwrap(),
        "findings-lock-io",
    );
    assert!(!r
        .cfg
        .pr_dir
        .join("lane-a.findings.0000000003.head")
        .exists());
}

/// Invalid input leaves every existing pair intact.
#[test]
fn deliver_refuses_bad_input() {
    let r = rig("writer", json!({}));
    let prompt = r._dir.path().join("prompt");
    let status = r.cfg.pr_dir.join("lane-a.status");
    fs::write(&prompt, "Fix the bug").unwrap();
    for (lane, head, cause) in [
        ("../escape", HEAD, "invalid-lane"),
        ("lane-a", "bad", "invalid-head"),
        ("lane-a", HEAD, "lane-status-unavailable"),
    ] {
        refused(producer(&r, lane, head).output().unwrap(), cause);
    }
    fs::create_dir(&status).unwrap();
    refused(
        producer(&r, "lane-a", HEAD).output().unwrap(),
        "lane-status-unavailable",
    );
    fs::remove_dir(&status).unwrap();
    write(
        &r,
        "lane-a.status",
        &format!("HEAD: {HEAD}\nHEAD: incomplete\n"),
    );
    refused(
        producer(&r, "lane-a", HEAD).output().unwrap(),
        "lane-head-invalid",
    );
    write(&r, "lane-a.status", &format!("HEAD: {HEAD}\n"));
    refused(
        producer(&r, "lane-a", &"c".repeat(40)).output().unwrap(),
        "lane-head-mismatch",
    );
    for (payload, cause) in [
        (vec![], "invalid-prompt-input"),
        (vec![0xff], "invalid-prompt-encoding"),
        (vec![0], "prompt-contains-nul"),
        (vec![b'x'; 65537], "prompt-too-large"),
    ] {
        fs::write(&prompt, payload).unwrap();
        refused(producer(&r, "lane-a", HEAD).output().unwrap(), cause);
    }
    fs::remove_file(&prompt).unwrap();
    refused(
        producer(&r, "lane-a", HEAD).output().unwrap(),
        "invalid-prompt-input",
    );
    fs::write(&prompt, "Fix the bug").unwrap();
    write(&r, "lane-a.findings.9999999999.txt", "existing");
    refused(
        producer(&r, "lane-a", HEAD).output().unwrap(),
        "findings-round-exhausted",
    );
    assert_eq!(
        fs::read_to_string(r.cfg.pr_dir.join("lane-a.findings.9999999999.txt")).unwrap(),
        "existing"
    );
    assert_eq!(fs::read_dir(&r.cfg.pr_dir).unwrap().count(), 3);
}
