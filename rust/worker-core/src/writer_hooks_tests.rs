use super::*;
use crate::git_test_support::{command, writer_clone, WriterClone};
use std::{fs, os::unix::fs::PermissionsExt};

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

fn cargo(fixture: &WriterClone) -> Command {
    Command::new(fixture.tools.join("cargo"))
}

#[test]
fn a_clone_without_hooks_is_refused_with_the_command_that_repairs_it() {
    let (directory, fixture) = fixture();
    let linked = directory.path().join("linked");
    let path = linked.to_str().unwrap();
    output(&fixture.clone, &["worktree", "add", "-q", "--detach", path]);
    let refusal = require(&fixture.clone, &fixture.registry).unwrap_err();
    assert!(refusal.starts_with("writer hooks missing"), "{refusal}");
    let repair = refusal.split_once("repair with: ").unwrap().1;
    let mut path = std::ffi::OsString::from(&fixture.tools);
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap());
    let mut shell = Command::new("sh");
    crate::git_test_support::configure(&mut shell, directory.path());
    let status = shell
        .args(["-c", repair])
        .env("PATH", path)
        .status()
        .unwrap();
    assert!(status.success(), "{repair}");
    require(&fixture.clone, &fixture.registry).unwrap();
    // The repair is for the worktree it names, not for one that existed already.
    require(&linked, &fixture.registry).unwrap_err();
}

#[test]
fn hooks_git_would_not_run_are_not_accepted() {
    let (_directory, fixture) = fixture();
    let hooks = fixture.hooks.to_str().unwrap();
    output(&fixture.clone, &["config", "core.hooksPath", hooks]);
    require(&fixture.clone, &fixture.registry).unwrap();
    fs::set_permissions(
        fixture.hooks.join("pre-push"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let refusal = require(&fixture.clone, &fixture.registry).unwrap_err();
    assert!(refusal.contains("no runnable"), "{refusal}");
}

#[test]
fn a_git_failure_refuses_and_a_foreign_repository_is_left_alone() {
    let (_directory, fixture) = fixture();
    let plain = tempfile::tempdir().unwrap();
    let refusal = require(plain.path(), &fixture.registry).unwrap_err();
    assert!(refusal.contains("git rev-parse failed"), "{refusal}");
    arm(plain.path(), &fixture.registry, cargo(&fixture)).unwrap_err();
    output(plain.path(), &["init", "-q"]);
    arm(plain.path(), &fixture.registry, cargo(&fixture)).unwrap();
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
    assert!(refusal.contains("no runnable"), "{refusal}");
    let absent = directory.path().join("absent");
    let refusal = arm(&fixture.clone, &absent, cargo(&fixture)).unwrap_err();
    assert!(refusal.contains("host registry"), "{refusal}");
}

#[test]
fn a_created_attempt_worktree_runs_the_managed_hooks() {
    let (directory, fixture) = fixture();
    let base = output(&fixture.clone, &["rev-parse", "HEAD"]);
    let create = |name: &str, number: u32, registry: &Path| {
        let id = crate::worktree::AttemptId::new("card", number);
        let dest = directory.path().join(name);
        let made = crate::worktree::create_armed(
            &fixture.clone,
            &base,
            &dest,
            &id,
            (registry, cargo(&fixture)),
        );
        (id, dest, made)
    };
    let (_, armed, made) = create("armed", 1, &fixture.registry);
    made.unwrap();
    crate::writer_publish::verify_managed_hooks(&armed).unwrap();

    let (id, refused, made) = create("refused", 2, &directory.path().join("no-hosts.json"));
    let error = made.unwrap_err().to_string();
    assert!(error.contains("host registry"), "{error}");
    assert!(!refused.exists());
    assert_eq!(
        output(&fixture.clone, &["branch", "--list", &id.branch()]),
        ""
    );
}
