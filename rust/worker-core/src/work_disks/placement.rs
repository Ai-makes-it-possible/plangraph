//! High-water admission on host-profile work drives.

use super::{
    configured_list,
    demand::{gigabytes, start_demand, HIGH_WATER_FREE_PERCENT},
    mounted_space, prepare_project_root,
    reading::drive_rules,
    worktree_root, CheckoutKind, DiskSpace, FreeShare, MixedMountRefusal, Selection,
    DRIVE_VARIABLES, MIN_FREE_BYTES,
};
use crate::host_profile::drive_policy::{check_drive_freshness, Choice, DrivePolicy};
use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    time::Instant,
};

/// The guest and any required backing volume observed in the same selection pass.
#[derive(Clone, Copy)]
pub(crate) struct DriveSpace {
    pub(crate) guest: DiskSpace,
    pub(crate) backing: Option<DiskSpace>,
    pub(crate) windows_guest: bool,
    pub(crate) expires: Option<Instant>,
}

impl From<DiskSpace> for DriveSpace {
    /// Use one filesystem for callers without a separate backing volume.
    fn from(guest: DiskSpace) -> Self {
        Self {
            guest,
            backing: None,
            windows_guest: false,
            expires: None,
        }
    }
}

impl DriveSpace {
    /// Report the guest capacity with free bytes limited by any backing volume.
    pub(super) fn effective(self) -> DiskSpace {
        DiskSpace {
            free: self
                .backing
                .map_or(self.guest.free, |disk| self.guest.free.min(disk.free)),
            total: self.guest.total,
        }
    }

    /// Refuse an observation that has aged out while visiting candidates.
    pub(super) fn ensure_current(self) -> io::Result<()> {
        check_drive_freshness(self.expires)
    }
}

/// Filter and select mount readings using the generated policy, or the legacy floor.
pub(crate) fn select_with_policy<'a, S: Into<DriveSpace>>(
    mounts: &[&'a Path],
    share: FreeShare,
    policy: Option<&DrivePolicy>,
    role: &str,
    mut sample: impl FnMut(&Path) -> io::Result<S>,
) -> io::Result<(&'a Path, DiskSpace)> {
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
        match sample(mount).map(Into::into).and_then(|space: DriveSpace| {
            space.ensure_current()?;
            Ok(space)
        }) {
            Ok(space) => {
                let shortage = std::iter::once((space.guest, ""))
                    .chain(space.backing.map(|disk| (disk, "backing volume: ")))
                    .find(|(disk, _)| !share.admits(*disk, floor));
                if let Some((disk, side)) = shortage {
                    below_floor = true;
                    demand |= share.asks_by_demand(disk, floor);
                    let shortage = share.shortage(disk, floor);
                    failures.push(format!("{}: {side}{shortage}", mount.display()));
                } else {
                    if policy.is_some_and(DrivePolicy::stops_at_first_eligible) {
                        return Ok((mount, space.effective()));
                    }
                    spaces.push(Some(space));
                    continue;
                }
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
    for (mount, space) in mounts.iter().zip(&mut spaces) {
        if let Some(Err(error)) = space.map(DriveSpace::ensure_current) {
            *space = None;
            unreadable = true;
            failures.push(format!("{}: {error}", mount.display()));
        }
    }
    let free: Vec<_> = spaces
        .iter()
        .map(|space| space.map(|space| space.effective().free))
        .collect();
    let end = spaces
        .iter()
        .flatten()
        .filter_map(|space| space.expires)
        .min();
    check_drive_freshness(end)?;
    let index = match policy {
        Some(policy) => policy.select(&free, role, end)?,
        None => Selection::MostFree.choose(&free, 0),
    };
    index
        .and_then(|i| spaces[i].map(|space| (mounts[i], space.effective())))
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

/// Determine whether a filesystem is below the high-water mark that the disk alarm watches.
pub fn below_high_water(space: DiskSpace) -> bool {
    space.meets_floor(0, HIGH_WATER_FREE_PERCENT)
}

/// Resolve a generated drive policy or an older mount list through the same selector, for
/// whom `choice` says.
pub(crate) fn resolve_worktree<S: Into<DriveSpace>>(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    rule: Selection,
    choice: &Choice,
    sample: impl Fn(&Path) -> io::Result<S>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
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
    let (mount, space) =
        select_with_policy(&candidates, percent, policy.as_ref(), "worktree", sample)?;
    Ok(Some((worktree_root(mount), space)))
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
    let [mounts, policy, selection, percent] = DRIVE_VARIABLES.map(env::var_os);
    let choice = Choice {
        new_writer: for_spawn,
        ..Choice::of_process()
    };
    let selected = resolve_worktree(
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
