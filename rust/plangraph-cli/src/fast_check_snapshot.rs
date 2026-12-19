//! Verify the filesystem snapshot before and after running the checks.

use super::Result;
use pg_worker_core::{git::LocalEnv, worktree};
use std::path::Path;

/// Bind the checkout to its Git registration and committed tree at both evidence boundaries.
pub(super) fn verify_checkout(
    local: &LocalEnv,
    path: &Path,
    identity: &Path,
    head: &str,
    tree: &str,
) -> Result<()> {
    let read = |args: &[&str]| {
        local
            .read(path, args)
            .map_err(|error| format!("FC-REFUSED: {error}"))
    };
    if worktree::detached::git_dir(path).map_err(|error| format!("FC-REFUSED: {error}"))?
        != identity
        || read(&["rev-parse", "HEAD"])? != head
        || read(&["rev-parse", "HEAD^{tree}"])? != tree
        || !read(&["branch", "--show-current"])?.is_empty()
    {
        return Err("FC-REFUSED: checkout identity, HEAD or tree changed".into());
    }
    let status = read(&[
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ])?;
    if !status.is_empty() {
        return Err(format!("FC-REFUSED: checkout changed\n{status}"));
    }
    if let Some(hidden) = worktree::detached::hidden_index_path(local, path)
        .map_err(|error| format!("FC-REFUSED: {error}"))?
    {
        return Err(format!("FC-REFUSED: checkout index hides {hidden}"));
    }
    Ok(())
}
