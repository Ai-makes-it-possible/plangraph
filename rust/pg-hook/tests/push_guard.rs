#![cfg(unix)]
//! The Bash guard refuses a push that switches off the pre-push hook on a protected branch.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Run the live adapter with a guard that allows everything, so only the Rust rules refuse.
fn guard(cwd: &Path, command: &str) -> Output {
    let state = tempfile::tempdir().unwrap();
    let allow = state.path().join("allow");
    pg_worker_core::executable_test_support::write_ready_executable(&allow, b"#!/bin/sh\nexit 0\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_guard-hook"))
        .args(["bash", "20000"])
        .arg(&allow)
        .env("FLEET_STATE_DIR", state.path())
        .env("HOME", state.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("PLANGRAPH_CONTROLLER_TEST_HOST")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let event = serde_json::json!({
        "tool_name": "Bash", "cwd": cwd, "tool_input": {"command": command},
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(event.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn git(root: &Path, args: &[&str]) {
    let output = pg_worker_core::git_test_support::command(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
}

/// A repository on `branch` with one commit and one push alias.
fn repository(branch: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", branch]);
    git(dir.path(), &["commit", "-qm", "base", "--allow-empty"]);
    git(dir.path(), &["config", "alias.yolo", "push --no-verify"]);
    dir
}

fn assert_refused(cwd: &Path, command: &str) {
    let output = guard(cwd, command);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{command}: {stderr}");
    assert!(stderr.contains("rule 3.55"), "{command}: {stderr}");
    assert!(stderr.contains("routing"), "{command}: {stderr}");
}

fn assert_allowed(cwd: &Path, command: &str) {
    let output = guard(cwd, command);
    assert!(output.status.success(), "{command}: {output:?}");
}

#[test]
fn a_bypass_to_a_protected_ref_is_refused() {
    let repo = repository("topic");
    for command in [
        "git push --no-verify origin land/train-x",
        "git push --no-verify origin batch/x",
        "git push origin lane/x --no-verify",
        "git push --no-veri origin train/x",
        "git push -n origin land/x",
        "git push -fn origin batch/x",
        "git push --no-verify origin topic:refs/heads/land/x",
        "git push --no-verify origin +batch/x",
        "git push --no-verify origin :lane/x",
        "git push --no-verify --delete origin lane/x",
        "git -c core.hooksPath=/dev/null push origin land/x",
        "git -c CORE.HOOKSPATH= push origin land/x",
        "git --config-env=core.hooksPath=EMPTY push origin batch/x",
        "git config core.hooksPath /dev/null && git push origin land/x",
        "git config --unset core.hooksPath; git push origin land/x",
        "GIT_CONFIG_COUNT=1 git push origin land/x",
        "export GIT_CONFIG_GLOBAL=/tmp/other; git push origin land/x",
        "env HOME=/tmp git push origin lane/x",
        "bash -c 'git push --no-verify origin land/x'",
        "eval git push --no-verify origin land/x",
        "true && timeout 60 git push --no-verify origin land/x",
        "flock /tmp/lock git push --no-verify origin land/x",
        "git yolo origin land/x",
        "git -c alias.p='push --no-verify' p origin batch/x",
        "git -c alias.q='!git push --no-verify origin land/x' q",
    ] {
        assert_refused(repo.path(), command);
    }
}

#[test]
fn a_bypass_whose_destination_cannot_be_read_is_refused() {
    let repo = repository("topic");
    for command in [
        "git push --no-verify --all origin",
        "git push --no-verify --mirror origin",
        "git push --no-verify origin \"$BRANCH\"",
        "git push --no-verify origin 'refs/heads/*:refs/heads/*'",
        "git push --no-verify origin $(cat target)",
        "printf land/x | xargs git push --no-verify origin",
        "FLAG=--no-verify; git push $FLAG origin land/x",
        "cd /nonexistent-directory; git push --no-verify",
    ] {
        assert_refused(repo.path(), command);
    }
}

#[test]
fn a_bypass_without_a_refspec_follows_the_current_branch() {
    let protected = repository("land/x");
    let topic = repository("topic");
    for command in [
        "git push --no-verify",
        "git push --no-verify origin",
        "git push --no-verify origin HEAD",
    ] {
        assert_refused(protected.path(), command);
        assert_allowed(topic.path(), command);
    }
    let path = protected.path().to_str().unwrap();
    assert_refused(topic.path(), &format!("git -C {path} push --no-verify"));
    assert_refused(topic.path(), &format!("cd {path} && git push --no-verify"));
    git(topic.path(), &["config", "push.default", "upstream"]);
    git(
        topic.path(),
        &["config", "branch.topic.merge", "refs/heads/batch/x"],
    );
    assert_refused(topic.path(), "git push --no-verify");
}

#[test]
fn ordinary_pushes_and_topic_refs_are_unchanged() {
    let repo = repository("topic");
    for command in [
        "git push origin land/train-x",
        "git push origin HEAD:batch/x",
        "git push \"$REMOTE\" lane/x",
        "git push --no-verify origin feature/x",
        "git push --no-verify origin HEAD:topic",
        "git push --no-verify origin codex/batch-x",
        "git push --no-verify --tags origin",
        "git push --no-verify origin tag land/x",
        "git push -o ci.skip origin land/x",
        "echo git push --no-verify origin land/x",
        "git commit -n -m 'git push --no-verify origin land/x'",
        "git config --get core.hooksPath && git push origin land/x",
        "git push origin land/x 2>&1",
    ] {
        assert_allowed(repo.path(), command);
    }
}
