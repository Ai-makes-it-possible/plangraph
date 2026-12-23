use super::*;
use crate::git_test_support::{command, writer_clone, WriterClone};
use std::fs;

/// Run fixture Git and return its trimmed output.
fn output(root: &Path, args: &[&str]) -> String {
    let output = command(root).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn fixture() -> (tempfile::TempDir, WriterClone) {
    let directory = tempfile::tempdir().unwrap();
    let fixture = writer_clone(directory.path());
    (directory, fixture)
}

#[test]
fn a_clone_without_hooks_is_refused_with_the_command_that_repairs_it() {
    let (directory, fixture) = fixture();
    let refusal = require(&fixture.clone, &fixture.registry).unwrap_err();
    assert!(refusal.starts_with("writer hooks missing"), "{refusal}");
    let repair = refusal.split_once("repair with: ").unwrap().1;
    let status = std::process::Command::new("sh")
        .args(["-c", repair])
        .env("HOME", directory.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "{repair}");
    require(&fixture.clone, &fixture.registry).unwrap();
}

#[test]
fn arming_a_clone_covers_it_and_its_later_worktrees() {
    let (directory, fixture) = fixture();
    let clone = &fixture.clone;
    output(clone, &["config", "extensions.worktreeConfig", "true"]);
    output(
        clone,
        &["config", "--worktree", "core.hooksPath", "tools/hooks"],
    );
    arm(&clone.join("tools"), &fixture.registry).unwrap();
    assert_eq!(
        output(clone, &["config", "--get", "core.hooksPath"]),
        fixture.hooks.to_str().unwrap()
    );
    let linked = directory.path().join("linked");
    output(
        clone,
        &[
            "worktree",
            "add",
            "--detach",
            "-q",
            linked.to_str().unwrap(),
        ],
    );
    require(&linked, &fixture.registry).unwrap();
}

#[test]
fn arming_a_linked_worktree_leaves_the_shared_configuration_alone() {
    let (directory, fixture) = fixture();
    let linked = directory.path().join("linked");
    output(
        &fixture.clone,
        &[
            "worktree",
            "add",
            "--detach",
            "-q",
            linked.to_str().unwrap(),
        ],
    );
    arm(&linked, &fixture.registry).unwrap();
    require(&linked, &fixture.registry).unwrap();
    require(&fixture.clone, &fixture.registry).unwrap_err();
}

#[test]
fn arming_leaves_a_foreign_repository_and_a_directory_without_git_alone() {
    let (_directory, fixture) = fixture();
    let plain = tempfile::tempdir().unwrap();
    arm(plain.path(), &fixture.registry).unwrap();
    output(plain.path(), &["init", "-q"]);
    arm(plain.path(), &fixture.registry).unwrap();
    require(plain.path(), &fixture.registry).unwrap();
    assert!(!command(plain.path())
        .args(["config", "--get", "core.hooksPath"])
        .status()
        .unwrap()
        .success());
}

#[test]
fn a_host_without_a_pinned_checkout_refuses_the_clone() {
    let (directory, fixture) = fixture();
    fs::remove_file(fixture.hooks.join("pre-push")).unwrap();
    let refusal = require(&fixture.clone, &fixture.registry).unwrap_err();
    assert!(refusal.contains("has no tools/hooks/pre-push"), "{refusal}");
    let refusal = arm(&fixture.clone, &directory.path().join("absent")).unwrap_err();
    assert!(refusal.contains("host registry"), "{refusal}");
}
