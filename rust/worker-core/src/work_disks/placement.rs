//! High-water admission on host-profile work drives.

use super::{
    demand::{gigabytes, start_demand, HIGH_WATER_FREE_PERCENT},
    mounted_space, prepare_project_root, resolve_worktree, worktree_disk_with_policy, CheckoutKind,
    DiskSpace, Selection, DRIVE_VARIABLES,
};
use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

/// Determine whether a filesystem is below the high-water mark that the disk alarm watches.
pub fn below_high_water(space: DiskSpace) -> bool {
    space.meets_floor(0, HIGH_WATER_FREE_PERCENT)
}

/// Select a drive for new work: apply the start demand, with the writers that `unbuilt` counts
/// on each mount, before the profile selects an eligible drive.
pub fn placement_disk_with_policy(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    unbuilt: impl Fn(&Path) -> usize,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    worktree_disk_with_policy(configured, percent, policy, |mount| {
        placement_space(sample(mount)?, unbuilt(mount))
    })
}

/// Reject a sample with less free space than a start asks for.
fn placement_space(space: DiskSpace, unbuilt_writers: usize) -> io::Result<DiskSpace> {
    let asked = start_demand(space.total, unbuilt_writers, HIGH_WATER_FREE_PERCENT);
    if space.total == 0 || space.free < asked {
        return Err(io::Error::other(format!(
            "work drive is above the high-water mark: {} for a new start",
            gigabytes(space.free, asked)
        )));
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
    let [mounts, policy, selection, percent] = DRIVE_VARIABLES.map(env::var_os);
    let selected = resolve_worktree(
        mounts.as_deref(),
        percent.as_deref(),
        policy.as_deref(),
        Selection::of_order(selection.and_then(|value| value.into_string().ok())),
        |mount| {
            let space = probe(mount)?;
            if for_spawn {
                placement_space(space, 0)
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
