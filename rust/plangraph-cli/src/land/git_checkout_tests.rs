//! A train checkout resolves `origin/main` to the source repository's own `origin/main`.
use super::Checkout;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn commit(dir: &Path, message: &str) -> String {
    git(dir, &["commit", "-q", "--allow-empty", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A source with an older local `main` and a newer remote one, as a writer clone has.
fn source(keep_local_main: bool) -> (tempfile::TempDir, PathBuf, String, String) {
    let (holder, path) = repo();
    let older = commit(&path, "older");
    let newer = commit(&path, "newer");
    git(&path, &["update-ref", "refs/remotes/origin/main", &newer]);
    if keep_local_main {
        git(&path, &["update-ref", "refs/heads/main", &older]);
    } else {
        git(&path, &["checkout", "-q", "--detach", &newer]);
        git(&path, &["branch", "-q", "-D", "main"]);
    }
    (holder, path, older, newer)
}

/// A repository whose directory name is a valid project id.
fn repo() -> (tempfile::TempDir, PathBuf) {
    let holder = tempfile::tempdir().unwrap();
    let path = holder.path().join("source");
    std::fs::create_dir(&path).unwrap();
    git(&path, &["init", "-q", "-b", "main"]);
    (holder, path)
}

#[test]
fn a_source_without_a_local_main_gives_its_remote_main_to_the_checkout() {
    let (_holder, path, _, newer) = source(false);
    let checkout = Checkout::new(&path, &newer).unwrap();
    assert_eq!(
        git(checkout.path(), &["rev-parse", "origin/main"]),
        newer,
        "base origin/main must resolve in the checkout"
    );
}

#[test]
fn an_older_local_main_never_stands_in_for_the_remote_main() {
    let (_holder, path, older, newer) = source(true);
    let checkout = Checkout::new(&path, &older).unwrap();
    assert_eq!(git(checkout.path(), &["rev-parse", "origin/main"]), newer);
}

#[test]
fn a_source_without_any_remote_main_keeps_the_clones_own_origin_main() {
    let (_holder, path) = repo();
    let only = commit(&path, "only");
    let checkout = Checkout::new(&path, &only).unwrap();
    assert_eq!(git(checkout.path(), &["rev-parse", "origin/main"]), only);
}

/// Replay the writer's unmerged change against remote main even without a local main.
#[test]
fn a_writer_branch_keeps_its_own_head_and_compares_against_remote_main() {
    let (_holder, path, _, base) = source(false);
    git(&path, &["checkout", "-q", "-b", "writer"]);
    let change = commit(&path, "writer change");
    let checkout = Checkout::new(&path, &change).unwrap();
    assert_eq!(git(checkout.path(), &["rev-parse", "HEAD"]), change);
    assert_eq!(git(checkout.path(), &["rev-parse", "origin/main"]), base);
    assert_eq!(
        git(checkout.path(), &["rev-list", "origin/main..HEAD"]),
        change
    );
}
