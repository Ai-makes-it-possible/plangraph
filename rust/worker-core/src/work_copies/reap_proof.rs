//! Proof that a terminal managed clone holds nothing its source does not have. Every Git read
//! ends by the stage deadline and within the cleaner's own limit.

use super::{CopyState, WorkCopy};
use crate::{
    cleanup_policy,
    disk_hygiene::GIT_LIMIT,
    host_command,
    work_disks::{self, CheckoutKind},
    workspace_launch::git_worktree_path,
    workspace_resolver::git_command,
};
use std::{
    fs::File,
    io::{self, Seek, Write},
    path::{Path, PathBuf},
    process::Output,
    time::Instant,
};

/// Every Git call of the proof: no caller environment, input only from `input`, and over by the
/// stage deadline and within the cleaner's limit. A call past its time is `TimedOut`.
fn git(dir: &Path, args: &[&str], input: Option<File>, end: Option<Instant>) -> io::Result<Output> {
    let limit = Instant::now() + GIT_LIMIT;
    let mut command = git_command(dir);
    command
        .args(["--no-optional-locks", "-c", "core.hooksPath=/dev/null"])
        .args(args);
    if let Some(input) = input {
        command.stdin(input);
    }
    host_command::capture_with_stdin(&mut command, end.map_or(limit, |end| end.min(limit)))
}

/// The trimmed text of a [`git`] read that has to succeed.
fn read(dir: &Path, args: &[&str], end: Option<Instant>) -> io::Result<String> {
    let output = git(dir, args, None, end)?;
    if !output.status.success() {
        return Err(io::Error::other("command failed"));
    }
    let text = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    Ok(text.trim().to_string())
}

/// Require a terminal managed clone with no unique commits or working changes.
pub(super) fn verify_disposable_until(
    row: &WorkCopy,
    roots: &[PathBuf],
    end: Option<Instant>,
) -> io::Result<()> {
    if row.state == CopyState::Live {
        return Err(io::Error::other("checkout is still live"));
    }
    if !matches!(row.state, CopyState::Ended | CopyState::Merged) || row.kind == CheckoutKind::Runs
    {
        return Err(io::Error::other("checkout has no verified end state"));
    }
    let path = &row.path;
    let canonical = git_worktree_path(&path.canonicalize()?);
    if &canonical != path
        || !path.join(".git").symlink_metadata()?.is_dir()
        || !roots.iter().any(|root| {
            work_disks::project_root(root, &row.project, row.kind)
                .is_ok_and(|parent| path.parent() == Some(parent.as_path()))
        })
    {
        return Err(io::Error::other(
            "checkout does not match the managed clone identity",
        ));
    }
    let repo = row
        .repository
        .as_deref()
        .ok_or_else(|| io::Error::other("checkout source unknown"))?;
    if git_worktree_path(&repo.canonicalize()?) == canonical {
        return Err(io::Error::other("checkout is the source repository"));
    }
    cleanup_policy::Policy::load()?.check_until(path, Some(repo), end)?;
    #[cfg(target_os = "linux")]
    crate::reap_journal::check_mounts(path)?;
    match row.creation_head.as_deref() {
        Some(base) => verify_published_clone(repo, path, base, end)?,
        None => verify_empty_clone(path, end)?,
    }
    let status = ["status", "--porcelain=v1", "--untracked-files=all"];
    if !read(path, &status, end)?.is_empty() {
        return Err(io::Error::other("checkout has working changes"));
    }
    Ok(())
}

/// Refuse a partial clone that has acquired any commits or local objects.
fn verify_empty_clone(path: &Path, end: Option<Instant>) -> io::Result<()> {
    read(path, &["symbolic-ref", "HEAD"], end)?;
    let refs = read(
        path,
        &[
            "--no-replace-objects",
            "rev-list",
            "--max-count=1",
            "--all",
            "--reflog",
        ],
        end,
    )?;
    let objects = read(path, &["count-objects", "-v"], end)?;
    if !refs.is_empty()
        || !["count: 0", "in-pack: 0"]
            .iter()
            .all(|expected| objects.lines().any(|line| line == *expected))
    {
        return Err(io::Error::other(
            "checkout creation head unknown and Git data exists",
        ));
    }
    Ok(())
}

/// Require the source to retain any commits created after the checkout was registered.
fn verify_published_clone(
    repo: &Path,
    path: &Path,
    base: &str,
    end: Option<Instant>,
) -> io::Result<()> {
    crate::git::check_rev(base).map_err(io::Error::other)?;
    let unique = read(
        path,
        &[
            "--no-replace-objects",
            "rev-list",
            "--max-count=1",
            "HEAD",
            "--all",
            "--reflog",
            "--not",
            base,
        ],
        end,
    )?;
    if !unique.is_empty() && !source_retains_refs(repo, path, base, end)? {
        return Err(io::Error::other("checkout contains unpushed commits"));
    }
    Ok(())
}

/// Require the source repository to retain clone refs and reflog tips under a published ref.
fn source_retains_refs(
    repo: &Path,
    clone: &Path,
    base: &str,
    end: Option<Instant>,
) -> io::Result<bool> {
    let tips = read(
        clone,
        &[
            "--no-replace-objects",
            "rev-list",
            "--no-walk",
            "HEAD",
            "--all",
            "--reflog",
        ],
        end,
    )?;
    let mut revisions = tempfile::tempfile()?;
    writeln!(revisions, "{tips}\n^{base}")?;
    revisions.rewind()?;
    let output = git(
        repo,
        &[
            "--no-replace-objects",
            "rev-list",
            "--max-count=1",
            "--not",
            "--branches",
            "--tags",
            "--remotes=origin",
            "--stdin",
        ],
        Some(revisions),
        end,
    )?;
    // An object absent from the source also fails the publication check.
    Ok(output.status.success() && output.stdout.iter().all(u8::is_ascii_whitespace))
}
