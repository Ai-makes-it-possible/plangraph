//! Admission for a configured pool of mounted worktree filesystems.
use crate::{
    disk_runtime::DiskSpace,
    host_profile::{
        drive_policy::{Choice, DrivePolicy},
        Selection,
    },
};
use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

mod demand;
mod inventory;
mod placement;
mod reading;
pub(crate) use demand::{gigabytes, FreeShare};
pub use demand::{start_demand, HIGH_WATER_FREE_PERCENT, UNBUILT_WRITER_BYTES};
use placement::runtime_disk;
pub use placement::{
    below_high_water, checkout_tempdir, profile_worktree_disk, repository_directory,
    repository_directory_with_probe,
};
pub(crate) use placement::{placement_space, preview_worktree_disk, resolve_worktree};
pub use reading::{manager_drive_variables, next_writer_drive, DriveReading, DRIVE_VARIABLES};
#[cfg(windows)]
mod windows;
pub use inventory::{outside_work_root, outside_work_roots};

pub const WORKTREE_MOUNTS: &str = "PLANGRAPH_WORKTREE_MOUNTS";
pub const WORKTREE_SELECTION: &str = "PLANGRAPH_WORKTREE_MOUNT_SELECTION";
pub const MIN_FREE_BYTES: u64 = 5 << 30;

/// A failed selection that measured a shortage on one mount and a fault on another.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct MixedMountRefusal(String);

/// Whether admission observed a shortage that reclaiming finished targets could relieve.
pub fn has_measured_shortage(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::StorageFull
        || error
            .get_ref()
            .is_some_and(|cause| cause.is::<MixedMountRefusal>())
}

impl Selection {
    /// The rule an order preference names; without one the drive with most free space wins.
    pub(crate) fn of_order(value: Option<String>) -> Self {
        match value.as_deref() {
            Some("ordered") => Self::Ordered,
            Some("pinned") => Self::Pinned,
            _ => Self::MostFree,
        }
    }
}

pub fn select_with<'a>(
    mounts: &[&'a Path],
    min_free_percent: u8,
    sample: impl FnMut(&Path) -> io::Result<DiskSpace>,
) -> io::Result<(&'a Path, DiskSpace)> {
    let share = FreeShare::Set(min_free_percent);
    select_with_policy(mounts, share, None, "worktree", sample)
}

/// Filter and select mount readings using the generated policy, or the legacy floor.
pub(crate) fn select_with_policy<'a>(
    mounts: &[&'a Path],
    share: FreeShare,
    policy: Option<&DrivePolicy>,
    role: &str,
    mut sample: impl FnMut(&Path) -> io::Result<DiskSpace>,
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
        match sample(mount) {
            Ok(space) if share.admits(space, floor) => {
                if policy.is_some_and(DrivePolicy::stops_at_first_eligible) {
                    return Ok((mount, space));
                }
                spaces.push(Some(space));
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
        .map(|space| space.map(|space| space.free))
        .collect();
    let index = match policy {
        Some(policy) => policy.select(&free, role)?,
        None => Selection::MostFree.choose(&free, 0),
    };
    index
        .and_then(|i| spaces[i].map(|space| (mounts[i], space)))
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

pub fn worktree_root(mount: &Path) -> PathBuf {
    mount.join("plangraph/worktrees")
}

/// Worktree roots corresponding to the configured mount list.
pub fn configured_roots() -> impl Iterator<Item = PathBuf> {
    let mounts = configured_mounts().into_iter();
    #[cfg(windows)]
    let roots = mounts.filter_map(|mount| windows::checked_root(&mount).ok());
    #[cfg(not(windows))]
    let roots = mounts.map(|mount| worktree_root(&mount));
    roots
}

pub fn configured_mounts() -> Vec<PathBuf> {
    configured_list(env::var_os(WORKTREE_MOUNTS).as_deref()).unwrap_or_default()
}

pub(crate) fn configured_list(value: Option<&OsStr>) -> Option<Vec<PathBuf>> {
    value
        .filter(|value| !value.is_empty())
        .map(|value| env::split_paths(value).collect())
}

pub fn build_inventory_with(
    list: Option<&OsStr>,
    probe: &impl crate::cargo_build_target::MountProbe,
) -> (
    Vec<crate::cargo_build_target::BuildRoot>,
    Vec<crate::cargo_build_target::Sample>,
) {
    use crate::cargo_build_target::{configured_mounts, verify, BuildRoot, Sample};
    let (mut roots, mut skipped) = (Vec::new(), Vec::new());
    let Some(mounts) = configured_mounts(list) else {
        return (roots, skipped);
    };
    let points = probe.mount_points();
    for mount in mounts {
        match verify(&mount, &points, probe, false) {
            Ok((_, (device, inode))) => roots.push(BuildRoot {
                primary: mount.join("plangraph/cargo-target"),
                writable: verify(&mount, &points, probe, true).is_ok(),
                mount,
                device,
                inode,
            }),
            Err(reason) => skipped.push(Sample {
                mount: PathBuf::from(mount.to_string_lossy().as_ref()),
                reason: Some(reason),
                ..Sample::default()
            }),
        }
    }
    (roots, skipped)
}

pub fn mounted_space(mount: &Path) -> io::Result<DiskSpace> {
    mounted_space_before(mount, None, None)
}

pub(crate) const UNAVAILABLE: &str = "work mount unavailable";

/// Check the spelling separately from resolving a live Unix filesystem.
pub(crate) fn valid_mount_path(path: &Path) -> bool {
    path.to_str()
        .and_then(|s| s.strip_prefix('/'))
        .is_some_and(|rest| {
            !rest.chars().any(char::is_control)
                && rest.split('/').all(|part| !matches!(part, "" | "." | ".."))
        })
}

/// Find the deepest mounted ancestor without treating the system root as a work drive.
pub(crate) fn containing_work_mount(
    path: &Path,
    mut is_mount: impl FnMut(&Path) -> io::Result<bool>,
) -> io::Result<&Path> {
    if !valid_mount_path(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid mount path",
        ));
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| io::Error::new(error.kind(), UNAVAILABLE))?;
    if canonical.as_os_str() != path.as_os_str() || !path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid mount path",
        ));
    }
    for candidate in path.ancestors().take_while(|path| path.parent().is_some()) {
        if is_mount(candidate)? {
            #[cfg(unix)]
            if candidate != path && !crate::private_targets::owned(path)? {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "work folder has a different owner",
                ));
            }
            return Ok(candidate);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotConnected, UNAVAILABLE))
}

/// Measure the configured folder's filesystem only after validating the managed root there.
#[cfg(unix)]
pub fn mounted_space_before(
    mount: &Path,
    deadline: Option<std::time::Instant>,
    command_path: Option<&OsStr>,
) -> io::Result<DiskSpace> {
    use std::os::unix::fs::MetadataExt;
    use std::{
        process::Command,
        time::{Duration, Instant},
    };
    if deadline.is_some_and(|end| Instant::now() >= end) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "work mount deadline",
        ));
    }
    let limit = Duration::from_secs(5);
    let cutoff = Instant::now() + limit;
    let cutoff = deadline.map_or(cutoff, |end| end.min(cutoff));
    let filesystem = containing_work_mount(mount, |candidate| {
        let mut command = Command::new("mountpoint");
        if let Some(path) = command_path {
            command.env("PATH", path);
        }
        let output = crate::host_command::capture_before(
            command.args(["-q", "--"]).arg(candidate),
            limit,
            Some(cutoff),
        )
        .map_err(|error| io::Error::new(error.kind(), UNAVAILABLE))?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(32) => Ok(false),
            _ => Err(io::Error::other(UNAVAILABLE)),
        }
    })?;
    let root = worktree_root(mount);
    let metadata = root.metadata()?;
    if !metadata.is_dir()
        || root.canonicalize()? != root
        || metadata.dev() != filesystem.metadata()?.dev()
    {
        return Err(io::Error::other(
            "worktree root is outside its work filesystem",
        ));
    }
    #[cfg(target_os = "linux")]
    {
        use crate::cargo_build_target::MountProbe;
        if !crate::host_readiness::BuildMountProbe.writable(&root, true) {
            return Err(io::Error::other("worktree root is not writable"));
        }
    }
    crate::disk_runtime::disk_space(filesystem)
}

#[cfg(windows)]
pub fn mounted_space_before(
    mount: &Path,
    deadline: Option<std::time::Instant>,
    _: Option<&OsStr>,
) -> io::Result<DiskSpace> {
    if deadline.is_some_and(|end| std::time::Instant::now() >= end) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "work mount deadline",
        ));
    }
    let root = windows::checked_root(mount)?;
    crate::disk_runtime::disk_space(&root)
}

#[cfg(not(any(unix, windows)))]
pub fn mounted_space_before(
    _: &Path,
    _: Option<std::time::Instant>,
    _: Option<&OsStr>,
) -> io::Result<DiskSpace> {
    Err(io::Error::other(
        "configured work mounts are unavailable on this platform",
    ))
}

/// Return the worktree root selected by the host's configured drive policy.
pub fn worktree_disk() -> io::Result<Option<(PathBuf, DiskSpace)>> {
    runtime_disk(false, mounted_space)
}

/// Resolve an eligible root for a new spawn, excluding drives above the high-water mark.
pub fn spawn_disk() -> io::Result<Option<(PathBuf, DiskSpace)>> {
    runtime_disk(true, mounted_space)
}

/// Resolve a mount list and percentage from host configuration using the supplied disk probe.
pub fn worktree_disk_with(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    worktree_disk_with_rule(configured, percent, Selection::MostFree, sample)
}

/// Resolve worktree placement using the legacy floors and an explicit drive preference.
pub fn worktree_disk_with_rule(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    rule: Selection,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    resolve_worktree(
        configured,
        percent,
        None,
        rule,
        &Choice::of_process(),
        sample,
    )
}

/// Apply generated per-drive floors and selection to the live mount probe.
pub fn worktree_disk_with_policy(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    let rule = Selection::MostFree;
    resolve_worktree(
        configured,
        percent,
        policy,
        rule,
        &Choice::of_process(),
        sample,
    )
}

/// The kind of Git checkout stored under a project's host work directory.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutKind {
    Runs,
    Clones,
    Trains,
    Review,
}

impl CheckoutKind {
    pub const ALL: [Self; 4] = [Self::Runs, Self::Clones, Self::Trains, Self::Review];
    /// Parse the checkout directory name accepted by the CLI and project adapters.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "runs" => Some(Self::Runs),
            "clones" => Some(Self::Clones),
            "trains" => Some(Self::Trains),
            "review" => Some(Self::Review),
            _ => None,
        }
    }
}

/// Compute the project directory for one checkout kind inside the selected host root.
pub fn project_root(root: &Path, project: &str, kind: CheckoutKind) -> io::Result<PathBuf> {
    let project = project.to_ascii_lowercase();
    if !crate::hosts::valid_repo_id(&project) || project.ends_with('.') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid work-root project id",
        ));
    }
    let kind = match kind {
        CheckoutKind::Runs => "runs",
        CheckoutKind::Clones => "clones",
        CheckoutKind::Trains => "trains",
        CheckoutKind::Review => "review",
    };
    Ok(root.join(project).join(kind))
}

/// Return the selected host root or report missing disk configuration.
pub fn required_work_root() -> io::Result<PathBuf> {
    worktree_disk()?
        .map(|(root, _)| root)
        .ok_or_else(|| io::Error::other("no host work root configured"))
}

/// Create the project and kind directories under a verified host root.
pub fn prepare_project_root(root: &Path, project: &str, kind: CheckoutKind) -> io::Result<PathBuf> {
    let root = crate::workspace_launch::git_worktree_path(&root.canonicalize()?);
    let path = project_root(&root, project, kind)?;
    for dir in [
        path.parent().expect("project root has parent"),
        path.as_path(),
    ] {
        match std::fs::create_dir(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !dir.symlink_metadata()?.is_dir()
            || crate::workspace_launch::git_worktree_path(&dir.canonicalize()?) != dir
        {
            return Err(io::Error::other(format!(
                "checkout directory escapes host root: {}",
                dir.display()
            )));
        }
    }
    Ok(path)
}
