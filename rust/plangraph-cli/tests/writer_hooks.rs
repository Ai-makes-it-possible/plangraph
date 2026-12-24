//! A launched writer clone carries the managed hooks, and a push without them is refused.
#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use pg_worker_core::git_test_support::{command, configure, writer_clone, WriterClone};
use std::{
    ffi::OsString,
    fs,
    path::Path,
    process::{Command, Output},
};

/// `PATH` with the fixture's `cargo` first.
fn tool_path(fixture: &WriterClone) -> OsString {
    let mut path = OsString::from(&fixture.tools);
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap());
    path
}

/// Run the installed CLI from the fixture clone under the fixture's host registry.
fn plangraph(fixture: &WriterClone, args: &[&str], env: &[(&str, &Path)]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    configure(&mut child, &fixture.clone);
    child
        .env("XDG_CONFIG_HOME", &fixture.config_home)
        .env("PATH", tool_path(fixture))
        .env(
            "PLANGRAPH_ENV_FILE",
            fixture.config_home.join("no-plangraph.env"),
        )
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE")
        .envs(env.iter().copied())
        .args(args)
        .output()
        .unwrap()
}

/// The hand and attended launches give the worktree they start in the managed hooks.
#[test]
fn spawn_writer_arms_the_worktree_it_launches_from() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = writer_clone(dir.path());
    let receiver = dir.path().join("spawner");
    write_executable(&receiver, "#!/bin/sh\ngit config --get core.hooksPath\n");
    let card = dir.path().join("card.json");
    let prompt = dir.path().join("prompt.txt");
    fs::write(&card, "{}").unwrap();
    fs::write(&prompt, "Plan item: demo:WRITER\n").unwrap();
    let args = [
        "spawn-writer",
        "--card",
        card.to_str().unwrap(),
        "--prompt-file",
        prompt.to_str().unwrap(),
    ];
    let result = plangraph(&fixture, &args, &[("PG_SPAWND_PYTHON", &receiver)]);
    assert!(result.status.success(), "{result:?}");
    let hooks = fixture.clone.join(".git/pg-managed-hooks-fixture");
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).trim(),
        hooks.to_str().unwrap()
    );
}

/// A Keeper address without a token file ends the launch before the checkout gets any hooks.
#[test]
fn a_launch_refused_for_its_keeper_settings_leaves_the_checkout_unarmed() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = writer_clone(dir.path());
    let missing = dir.path().join("missing");
    let missing = missing.to_str().unwrap();
    let args = ["spawn-writer", "--card", missing, "--prompt-file", missing];
    let address = Path::new("http://127.0.0.1:8765");
    let refused = plangraph(&fixture, &args, &[("PG_URL", address)]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("PG_TOKEN_FILE"), "{stderr}");
    let configured = command(&fixture.clone)
        .args(["config", "--worktree", "--get", "core.hooksPath"])
        .status()
        .unwrap();
    assert!(!configured.success());
    assert!(!fixture.clone.join(".git/pg-managed-hooks-fixture").exists());
}

/// `land-train push` refuses a clone without the hooks and runs them once the named repair ran.
#[test]
fn land_push_refuses_a_clone_without_hooks_and_names_the_repair() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = writer_clone(dir.path());
    let remote = dir.path().join("remote.git");
    fs::create_dir(&remote).unwrap();
    let branch = "land/train-fixture";
    let git = |root: &Path, args: &[&str]| {
        let status = command(root).args(args).status().unwrap();
        assert!(status.success(), "{args:?}");
    };
    git(&remote, &["init", "-q", "--bare"]);
    git(
        &fixture.clone,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&fixture.clone, &["branch", branch]);
    let manifest = fixture
        .clone
        .join(format!(".git/plangraph/train-manifests/{branch}.heads"));
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(manifest, "fixture\n").unwrap();
    let args = [
        "land-train",
        "push",
        "--repo",
        fixture.clone.to_str().unwrap(),
        "--branch",
        branch,
    ];
    let refused = plangraph(&fixture, &args, &[]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{stderr}");
    let repair = stderr.split_once("repair with: ").unwrap().1;
    let repair = repair.lines().next().unwrap();
    let mut shell = Command::new("sh");
    configure(&mut shell, &fixture.clone);
    assert!(shell
        .args(["-c", repair])
        .env("PATH", tool_path(&fixture))
        .status()
        .unwrap()
        .success());
    let marker = fixture
        .clone
        .join(".git/pg-managed-hooks-fixture/pre-push.ran");
    assert!(!marker.exists());
    let pushed = plangraph(&fixture, &args, &[]);
    assert!(pushed.status.success(), "{pushed:?}");
    assert!(marker.is_file());
}
