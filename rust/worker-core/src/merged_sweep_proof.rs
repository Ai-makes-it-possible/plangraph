//! The proof that a checkout is still what the sweep judged, and its removal.
use crate::disk_hygiene::{git, git_by};
use pg_reap::Worktree;
use std::{io, path::Path, time::Instant};

/// Refuse a checkout whose head moved or that holds any change or ignored file.
pub(crate) fn verify_checkout(tree: &Worktree) -> io::Result<()> {
    verify_checkout_by(tree, None)
}

/// [`verify_checkout`] in a cleanup stage: every read ends by `end`.
fn verify_checkout_by(tree: &Worktree, end: Option<Instant>) -> io::Result<()> {
    unchanged(tree, end, |_| false)
}

/// [`verify_checkout_by`] for a finished run's tree, whose ignored Python caches go with it.
#[cfg(target_os = "linux")]
pub(crate) fn verify_run_checkout(tree: &Worktree, end: Option<Instant>) -> io::Result<()> {
    unchanged(tree, end, inside_python_cache)
}

/// Whether the `git status` path lies in a Python cache folder; a file with such a name does not.
#[cfg(target_os = "linux")]
fn inside_python_cache(entry: &str) -> bool {
    entry.rsplit_once('/').is_some_and(|(folders, _)| {
        folders
            .split('/')
            .any(|name| matches!(name, "__pycache__" | ".pytest_cache"))
    })
}

/// The head and branch are as recorded and only `expendable` ignored paths are present.
fn unchanged(
    tree: &Worktree,
    end: Option<Instant>,
    expendable: fn(&str) -> bool,
) -> io::Result<()> {
    let path = Path::new(&tree.path);
    let read = |args: &[&str]| git_by(path, args, end);
    let status = [
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignored",
    ];
    if read(&["rev-parse", "HEAD"])?.trim() != tree.head
        || read(&["rev-parse", "--symbolic-full-name", "HEAD"])?.trim()
            != tree.branch.as_deref().unwrap_or("HEAD")
        || read(&status)?
            .split_terminator('\0')
            .any(|row| !row.strip_prefix("!! ").is_some_and(expendable))
    {
        return Err(io::Error::other("worktree changed before removal"));
    }
    Ok(())
}

/// No --force, and branch deletion compares the recorded SHA atomically.
pub fn remove(repo: &Path, tree: &Worktree) -> io::Result<()> {
    verify_checkout(tree)?;
    let path = Path::new(&tree.path);
    crate::cleanup_policy::remove(path, Some(repo), None, "merged-worktree-sweep", || {
        git(repo, &["worktree", "remove", "--", &tree.path]).map(drop)
    })?;
    if let Some(branch) = &tree.branch {
        git(repo, &["update-ref", "-d", branch, &tree.head])?;
    }
    Ok(())
}
