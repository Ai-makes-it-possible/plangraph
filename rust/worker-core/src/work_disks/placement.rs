//! High-water admission on host-profile work drives.

use super::{
    mounted_space, prepare_project_root, runtime_disk, worktree_disk_with_policy, CheckoutKind,
    DiskSpace,
};
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

pub const HIGH_WATER_FREE_PERCENT: u8 = 15;

/// Determine whether a filesystem has reached the placement high-water mark.
pub fn below_high_water(space: DiskSpace) -> bool {
    space.meets_floor(0, HIGH_WATER_FREE_PERCENT)
}

/// Apply the high-water mark before the profile selects an eligible drive.
pub fn placement_disk_with_policy(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    worktree_disk_with_policy(configured, percent, policy, |mount| {
        let space = sample(mount)?;
        if !below_high_water(space) {
            return Err(io::Error::other("work drive is above the high-water mark"));
        }
        Ok(space)
    })
}

/// Select and prepare the configured checkout directory for a source repository.
pub fn repository_directory(repo: &Path, kind: CheckoutKind) -> io::Result<Option<PathBuf>> {
    repository_directory_with_probe(repo, kind, mounted_space)
}

/// Prepare the checkout directory using the supplied work filesystem readings.
pub fn repository_directory_with_probe(
    repo: &Path,
    kind: CheckoutKind,
    probe: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<PathBuf>> {
    let Some((root, _)) = runtime_disk(kind == CheckoutKind::Runs, probe)? else {
        return Ok(None);
    };
    prepare_project_root(&root, &crate::work_copies::project(repo)?, kind).map(Some)
}

/// Create a disposable checkout directory in the configured project root when available.
pub fn checkout_tempdir(
    repo: &Path,
    kind: CheckoutKind,
    prefix: &str,
) -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    match repository_directory(repo, kind)? {
        Some(root) => builder.tempdir_in(crate::workspace_launch::git_worktree_path(&root)),
        None => builder.tempdir(),
    }
}
