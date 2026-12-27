//! High-water admission on host-profile work drives.

use super::{
    configured_list,
    demand::{gigabytes, start_demand, HIGH_WATER_FREE_PERCENT},
    mounted_space, prepare_project_root,
    reading::drive_rules,
    worktree_root, CheckoutKind, DiskSpace, FreeShare, MixedMountRefusal, Selection,
    DRIVE_VARIABLES, MIN_FREE_BYTES,
};
use crate::host_profile::{
    drive_policy::{Choice, DrivePolicy},
    HostProfile,
};
use std::{
    env,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

/// Determine whether a filesystem is below the high-water mark that the disk alarm watches.
pub fn below_high_water(space: DiskSpace) -> bool {
    space.meets_floor(0, HIGH_WATER_FREE_PERCENT)
}

/// Resolve a generated drive policy or an older mount list through the same selector, for
/// whom `choice` says.
pub(crate) fn resolve_worktree(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    rule: Selection,
    choice: &Choice,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    resolve_worktree_disk(configured, percent, policy, rule, choice, sample)
        .map(|disk| disk.map(WorktreeDisk::into_root_and_space))
}

/// One managed worktree root and the floor used to select it.
pub(crate) struct WorktreeDisk {
    pub root: PathBuf,
    pub space: DiskSpace,
    pub required_free: u64,
}

impl WorktreeDisk {
    /// Keep the root-and-space result for callers that only use the selected drive.
    fn into_root_and_space(self) -> (PathBuf, DiskSpace) {
        (self.root, self.space)
    }
}

/// Apply the existing worktree selector and retain the chosen mount's floor.
fn resolve_worktree_disk(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    rule: Selection,
    choice: &Choice,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<WorktreeDisk>> {
    let Some(mounts) = configured_list(configured) else {
        if policy.is_some() {
            return Err(io::Error::other(
                "disk_low: generated worktree policy has no mount list",
            ));
        }
        return Ok(None);
    };
    let candidates: Vec<_> = mounts.iter().map(PathBuf::as_path).collect();
    let (percent, policy) = drive_rules(mounts.len(), percent, policy, rule, choice)?;
    let (mount, space, required_free) =
        select_with_floor(&candidates, percent, policy.as_ref(), "worktree", sample)?;
    Ok(Some(WorktreeDisk {
        root: worktree_root(mount),
        space,
        required_free,
    }))
}

/// Filter and select mount readings using the generated policy, or the legacy floor.
pub(crate) fn select_with_policy<'a>(
    mounts: &[&'a Path],
    share: FreeShare,
    policy: Option<&DrivePolicy>,
    role: &str,
    sample: impl FnMut(&Path) -> io::Result<DiskSpace>,
) -> io::Result<(&'a Path, DiskSpace)> {
    select_with_floor(mounts, share, policy, role, sample).map(|(mount, space, _)| (mount, space))
}

/// Return the eligible mount, its measurement and its effective free-space floor.
fn select_with_floor<'a>(
    mounts: &[&'a Path],
    share: FreeShare,
    policy: Option<&DrivePolicy>,
    role: &str,
    mut sample: impl FnMut(&Path) -> io::Result<DiskSpace>,
) -> io::Result<(&'a Path, DiskSpace, u64)> {
    let min_free_percent = share.percent();
    if min_free_percent >= 100 || (min_free_percent == 0 && policy.is_none()) {
        return Err(io::Error::other(
            "disk_low: free percentage must be in 1..=99",
        ));
    }
    let mut spaces = Vec::new();
    let mut failures = Vec::new();
    let mut below_floor = false;
    let mut unreadable = false;
    let mut demand = false;
    for (i, &mount) in mounts.iter().enumerate() {
        let floor = policy.map_or(MIN_FREE_BYTES, |policy| policy.floor(i));
        match sample(mount) {
            Ok(space) if share.admits(space, floor) => {
                let required_free = share.required_free(space, floor);
                if policy.is_some_and(DrivePolicy::stops_at_first_eligible) {
                    return Ok((mount, space, required_free));
                }
                spaces.push(Some((space, required_free)));
                continue;
            }
            Ok(space) => {
                below_floor = true;
                demand |= share.asks_by_demand(space, floor);
                let shortage = share.shortage(space, floor);
                failures.push(format!("{}: {shortage}", mount.display()));
            }
            Err(error) => {
                let full = error.kind() == io::ErrorKind::StorageFull;
                below_floor |= full;
                unreadable |= !full;
                // Only the start demand of a new writer refuses a drive while it is read.
                demand |= full;
                failures.push(format!("{}: {error}", mount.display()));
            }
        }
        spaces.push(None);
        if policy.is_some_and(DrivePolicy::pinned) {
            break;
        }
    }
    let free: Vec<_> = spaces
        .iter()
        .map(|space| space.map(|(space, _)| space.free))
        .collect();
    let index = match policy {
        Some(policy) => policy.select(&free, role)?,
        None => Selection::MostFree.choose(&free, 0),
    };
    index
        .and_then(|i| spaces[i].map(|(space, floor)| (mounts[i], space, floor)))
        .ok_or_else(|| {
            let policy = if policy.is_some_and(DrivePolicy::profiled) {
                format!("satisfies generated {role} policy")
            } else {
                share.rule(demand)
            };
            let message = format!("disk_low: no work mount {policy} ({})", failures.join("; "));
            match (below_floor, unreadable) {
                (true, false) => io::Error::new(io::ErrorKind::StorageFull, message),
                (true, true) => io::Error::other(MixedMountRefusal(message)),
                (false, _) => io::Error::other(message),
            }
        })
}

/// Reject a sample with less free space than a start asks for.
pub(crate) fn placement_space(space: DiskSpace, unbuilt_writers: usize) -> io::Result<DiskSpace> {
    let asked = start_demand(space.total, unbuilt_writers, HIGH_WATER_FREE_PERCENT);
    if space.total == 0 || space.free < asked {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "work drive is above the high-water mark: {} for a new start",
                gigabytes(space.free, asked)
            ),
        ));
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
    runtime_disk_with(for_spawn, false, probe, DRIVE_VARIABLES.map(env::var_os))
        .map(|disk| disk.map(WorktreeDisk::into_root_and_space))
}

/// Preview the same managed root as seat admission's host work-disk command.
pub(crate) fn preview_worktree_disk(
    lookup: impl Fn(&str) -> Option<OsString>,
    probe: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<WorktreeDisk>> {
    runtime_disk_with(false, true, probe, DRIVE_VARIABLES.map(lookup))
}

/// Select the worktree disk using the local profile rather than inherited drive variables.
pub fn profile_worktree_disk(
    profile: &HostProfile,
    home: &Path,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    let mut generated = profile.env(&home.to_string_lossy(), 0, &|_| None);
    let variables = DRIVE_VARIABLES.map(|key| generated.remove(key).map(OsString::from));
    runtime_disk_with(false, false, mounted_space, variables)
        .map(|disk| disk.map(WorktreeDisk::into_root_and_space))
}

/// Apply the same chooser to process or profile settings.
fn runtime_disk_with(
    for_spawn: bool,
    preview: bool,
    probe: impl Fn(&Path) -> io::Result<DiskSpace>,
    [mounts, policy, selection, percent]: [Option<OsString>; 4],
) -> io::Result<Option<WorktreeDisk>> {
    let choice = Choice {
        new_writer: for_spawn,
        preview,
        ..Choice::of_process()
    };
    let selected = resolve_worktree_disk(
        mounts.as_deref(),
        percent.as_deref(),
        policy.as_deref(),
        Selection::of_order(selection.and_then(|value| value.into_string().ok())),
        &choice,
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
        .map(|mut disk| -> io::Result<_> {
            let mount = disk
                .root
                .ancestors()
                .nth(2)
                .ok_or_else(|| io::Error::other("work drive path unavailable"))?;
            disk.root = super::windows::checked_root(mount)?;
            Ok(disk)
        })
        .transpose()?;
    Ok(selected)
}
