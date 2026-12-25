#![cfg(unix)]
//! Managed hooks stay in force in every worktree, whatever happens to the one they came from.

use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Keep a command away from this host's Git configuration and writer identity.
fn isolate(command: &mut Command) -> &mut Command {
    for name in [
        "PG_WRITER_PLAN_ITEMS",
        "PG_WRITER_MODEL",
        "PG_WRITER_RUN_ID",
    ] {
        command.env_remove(name);
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
}

fn git(root: &Path, args: &[&str]) -> Output {
    let mut command = pg_worker_core::git_test_support::command(root);
    isolate(command.args(args)).output().unwrap()
}

fn ok(root: &Path, args: &[&str]) -> String {
    let output = git(root, args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A repository with the gate and a delegate pre-push that refuses every push it sees.
fn repository(root: &Path) {
    std::fs::create_dir_all(root.join("tools/hooks")).unwrap();
    std::fs::write(
        root.join("tools/ci_commit_gate.py"),
        include_bytes!("../../../tools/ci_commit_gate.py"),
    )
    .unwrap();
    pg_worker_core::executable_test_support::write_ready_executable(
        root.join("tools/hooks/pre-push"),
        b"#!/bin/sh\necho delegate-ran >&2\nexit 42\n",
    );
    ok(root, &["init", "-q", "-b", "main"]);
    ok(root, &["add", "."]);
    ok(root, &["commit", "-qm", "base"]);
}

fn installer(checkout: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_commit-msg"));
    isolate(command.arg("--install-managed").arg(checkout))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn install(checkout: &Path) {
    let output = installer(checkout).output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn add(from: &Path, path: &Path) {
    ok(
        from,
        &["worktree", "add", "-q", "--detach", path.to_str().unwrap()],
    );
}

#[test]
fn a_worktree_added_from_an_armed_one_keeps_its_hooks_after_the_first_is_removed() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let (main, first, second) = (root.join("main"), root.join("first"), root.join("second"));
    repository(&main);
    let origin = root.join("origin.git");
    ok(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    ok(
        &main,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    ok(&main, &["push", "-q", "origin", "main"]);
    add(&main, &first);
    install(&first);
    add(&first, &second);
    ok(
        &main,
        &["worktree", "remove", "--force", first.to_str().unwrap()],
    );

    let remote = root.join("remote.git");
    ok(&root, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    let push = git(
        &second,
        &["push", remote.to_str().unwrap(), "HEAD:refs/heads/topic"],
    );
    let stderr = String::from_utf8_lossy(&push.stderr);
    assert!(!push.status.success(), "{push:?}");
    assert!(stderr.contains("delegate-ran"), "{stderr}");

    let commit = git(&second, &["commit", "--allow-empty", "-m", "no trailer"]);
    let stderr = String::from_utf8_lossy(&commit.stderr);
    assert!(
        !commit.status.success() && stderr.contains("Writer"),
        "{stderr}"
    );
}

#[test]
fn two_installs_at_the_same_time_both_succeed() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let main = root.join("main");
    repository(&main);
    let paths = [root.join("first"), root.join("second")];
    for path in &paths {
        add(&main, path);
    }
    let running: Vec<_> = paths
        .iter()
        .map(|path| installer(path).spawn().unwrap())
        .collect();
    for child in running {
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    ok(&main, &["config", "--unset", "extensions.worktreeConfig"]);
    let lock = main.join(".git/config.lock");
    std::fs::write(&lock, "").unwrap();
    let held = installer(&main).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    std::fs::remove_file(&lock).unwrap();
    let output = held.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn the_shared_setting_is_written_only_when_it_is_not_true() {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().canonicalize().unwrap().join("main");
    repository(&main);
    ok(&main, &["config", "extensions.worktreeConfig", "true"]);
    std::fs::write(main.join(".git/config.lock"), "").unwrap();
    install(&main);
}
