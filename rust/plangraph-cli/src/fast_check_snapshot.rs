//! Verify the filesystem snapshot before and after running the checks.

use super::Result;
use pg_worker_core::{
    git::{git_bytes, git_env},
    worktree,
};
use std::path::Path;

/// Bind the checkout to its Git registration and committed tree at both evidence boundaries.
pub(super) fn verify_checkout(path: &Path, identity: &Path, head: &str, tree: &str) -> Result<()> {
    let read = |args: &[&str]| {
        git_env(path, args, &[("GIT_NO_REPLACE_OBJECTS", "1")])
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
    // Git status omits paths marked assume-unchanged or skip-worktree, even if their bytes differ.
    let flags = git_bytes(path, &["ls-files", "-v", "-z"])
        .map_err(|error| format!("FC-REFUSED: {error}"))?;
    if let Some(entry) = flags.split(|byte| *byte == 0).find(|entry| {
        entry
            .first()
            .is_some_and(|flag| flag.is_ascii_lowercase() || *flag == b'S')
    }) {
        return Err(format!(
            "FC-REFUSED: checkout index hides {}",
            String::from_utf8_lossy(&entry[2..])
        ));
    }
    Ok(())
}
