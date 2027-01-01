//! Bind managed hook installation to the Git directory owned by a native checkout.
use super::{canonical, git};
use crate::{
    work_copies,
    work_disks::{self, CheckoutKind},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Locate a clone's own Git directory or a linked worktree's reciprocal registration.
pub(super) fn checkout_git_dir(checkout: &Path) -> Option<PathBuf> {
    let git_dir = PathBuf::from(git(checkout, &["rev-parse", "--absolute-git-dir"]).ok()?);
    let git_file = checkout.join(".git");
    if canonical(&git_dir).as_ref() != Some(&git_dir) {
        return None;
    }
    let metadata = git_file.symlink_metadata().ok()?;
    if metadata.is_dir() && git_dir == git_file {
        return Some(git_dir);
    }
    let backlink = git_dir.join("gitdir");
    if !metadata.is_file() || !backlink.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let common = common_dir(checkout).ok()?;
    let link = fs::read_to_string(backlink).ok()?;
    (git_dir.parent() == Some(common.join("worktrees").as_path())
        && canonical(&git_dir.join(link.trim_end())).as_ref() == Some(&git_file))
    .then_some(git_dir)
}

/// Check a native run's assigned location and source before changing its Git configuration.
pub fn verify_native_checkout(
    source: &Path,
    checkout: &Path,
    default: &Path,
    run_id: &str,
    merge: bool,
) -> Result<(), String> {
    let refusal = "prepare writer hooks: checkout is not owned by this native run";
    let project = work_copies::project(source).map_err(|_| refusal)?;
    let assigned = checkout == default
        || work_disks::configured_roots()
            .filter_map(|root| canonical(&root))
            .any(|root| {
                work_disks::project_root(&root, &project, CheckoutKind::Runs).is_ok_and(|parent| {
                    parent.join(run_id) == checkout && canonical(&parent).as_ref() == Some(&parent)
                })
            });
    if !crate::run::record::valid_run_id(run_id)
        || !assigned
        || canonical(checkout).as_deref() != Some(checkout)
        || Path::new(&git(checkout, &["rev-parse", "--show-toplevel"])?) != checkout
    {
        return Err(refusal.into());
    }
    let git_dir = checkout_git_dir(checkout).ok_or(refusal)?;
    let checkout_common = common_dir(checkout)?;
    if checkout_common == common_dir(source)? && git_dir != checkout_common {
        let registered = git(source, &["worktree", "list", "--porcelain", "-z"])?;
        if registered.split("\0\0").any(|entry| {
            entry
                .split('\0')
                .next()
                .and_then(|line| line.strip_prefix("worktree "))
                == checkout.to_str()
        }) {
            return Ok(());
        }
    }
    if merge && checkout_common == checkout.join(".git") && git_dir == checkout_common {
        let base_pin = format!("refs/plangraph/native/{run_id}/base");
        if git(checkout, &["rev-parse", "--verify", &base_pin])?
            == git(source, &["rev-parse", "--verify", &base_pin])?
            && git(checkout, &["remote", "get-url", "origin"])?
                == git(source, &["remote", "get-url", "origin"])?
        {
            return Ok(());
        }
    }
    Err(refusal.into())
}

/// Resolve the repository shared by the source checkout and its linked worktrees.
fn common_dir(checkout: &Path) -> Result<PathBuf, String> {
    git(
        checkout,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(PathBuf::from)
}
