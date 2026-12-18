//! High-water admission on host-profile work drives.

use super::{
    mounted_space, ordered_rule, prepare_project_root, resolve_worktree, worktree_disk_with_policy,
    CheckoutKind, DiskSpace, WORKTREE_MOUNTS, WORKTREE_SELECTION,
};
use crate::host_profile::WORKTREE_POLICY;
use std::{
    env,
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
        placement_space(sample(mount)?)
    })
}

/// Reject a sample above the placement high-water mark.
pub(super) fn placement_space(space: DiskSpace) -> io::Result<DiskSpace> {
    if !below_high_water(space) {
        return Err(io::Error::other("work drive is above the high-water mark"));
    }
    Ok(space)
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
/// Apply the runtime profile and normalize Windows mount spelling.
pub(super) fn runtime_disk(
    for_spawn: bool,
    probe: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    let selected = resolve_worktree(
        env::var_os(WORKTREE_MOUNTS).as_deref(),
        env::var_os("PLANGRAPH_DISK_MIN_FREE_PERCENT").as_deref(),
        env::var_os(WORKTREE_POLICY).as_deref(),
        ordered_rule(WORKTREE_SELECTION),
        |mount| {
            let space = probe(mount)?;
            if for_spawn {
                placement_space(space)
            } else {
                Ok(space)
            }
        },
    )?;
    #[cfg(windows)]
    let selected = selected
        .map(|(root, space)| -> io::Result<_> {
            let mount = root
                .ancestors()
                .nth(2)
                .ok_or_else(|| io::Error::other("work drive path unavailable"))?;
            Ok((super::windows::checked_root(mount)?, space))
        })
        .transpose()?;
    Ok(selected)
}
