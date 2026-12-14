//! Linked worktree lifecycle for commands that already own their checkout.

use super::{create, remove, Owner};
use crate::{cleanup_policy, git, workspace_launch::git_worktree_path, worktree};
use std::{fs, io, path::Path};

/// Create a detached linked checkout under the repository's mutation lock.
pub fn attach(repo: &Path, path: &Path, revision: &str, owner: Owner<'_>) -> io::Result<()> {
    git::check_rev(revision).map_err(io::Error::other)?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("worktree parent required"))?;
    fs::create_dir_all(parent)?;
    let _lock = worktree::mutation_lock(repo).map_err(io::Error::other)?;
    create(repo, path, owner, || {
        git::git(
            repo,
            &[
                "--no-replace-objects",
                "worktree",
                "add",
                "--quiet",
                "--detach",
                "--",
                &git_worktree_path(path).to_string_lossy(),
                revision,
            ],
        )
        .map(drop)
        .map_err(io::Error::other)
    })
}

/// Unregister an owned linked checkout, discarding its temporary build output.
pub fn detach(repo: &Path, path: &Path) -> io::Result<()> {
    let _lock = worktree::mutation_lock(repo).map_err(io::Error::other)?;
    let state = worktree::repository_state_dir(repo).map_err(io::Error::other)?;
    remove(path, || {
        cleanup_policy::remove(
            path,
            Some(repo),
            Some(&state),
            "owned-linked-work-copy",
            || {
                git::git(
                    repo,
                    &[
                        "worktree",
                        "remove",
                        "--force",
                        "--",
                        &git_worktree_path(path).to_string_lossy(),
                    ],
                )
                .map(drop)
                .map_err(io::Error::other)
            },
        )
    })
}
