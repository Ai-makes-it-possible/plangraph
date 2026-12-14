//! Admission for a configured pool of mounted worktree filesystems.
use crate::{
    disk_runtime::DiskSpace,
    host_profile::{
        drive_policy::{minimum_percent, DrivePolicy},
        Selection, WORKTREE_POLICY,
    },
};
use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

mod inventory;
mod placement;
pub use placement::{below_high_water, placement_disk_with_policy};
#[cfg(windows)]
mod windows;
pub use inventory::{outside_work_root, outside_work_roots};

pub const WORKTREE_MOUNTS: &str = "PLANGRAPH_WORKTREE_MOUNTS";
pub const MIN_FREE_BYTES: u64 = 5 << 30;

pub fn select_with<'a>(
    mounts: &[&'a Path],
    min_free_percent: u8,
    sample: impl FnMut(&Path) -> io::Result<DiskSpace>,
) -> io::Result<(&'a Path, DiskSpace)> {
    select_with_policy(mounts, min_free_percent, None, "worktree", sample)
}

/// Filter and select mount readings using the generated policy, or the legacy floor.
pub(crate) fn select_with_policy<'a>(
    mounts: &[&'a Path],
    min_free_percent: u8,
    policy: Option<&DrivePolicy>,
    role: &str,
    mut sample: impl FnMut(&Path) -> io::Result<DiskSpace>,
) -> io::Result<(&'a Path, DiskSpace)> {
    if min_free_percent >= 100 || (min_free_percent == 0 && policy.is_none()) {
        return Err(io::Error::other(
            "disk_low: free percentage must be in 1..=99",
        ));
    }
    let mut spaces = Vec::new();
    let mut failures = Vec::new();
    for (i, &mount) in mounts.iter().enumerate() {
        let floor = policy.map_or(MIN_FREE_BYTES, |policy| policy.floor(i));
        match sample(mount) {
            Ok(space) if space.meets_floor(floor, min_free_percent) => {
                if policy.is_some_and(DrivePolicy::stops_at_first_eligible) {
                    return Ok((mount, space));
                }
                spaces.push(Some(space));
                continue;
            }
            Ok(space) => failures.push(format!(
                "{}: {} of {} bytes free",
                mount.display(),
                space.free,
                space.total
            )),
            Err(error) => failures.push(format!("{}: {error}", mount.display())),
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
            if policy.is_some() {
                return io::Error::other(format!(
                    "disk_low: no work mount satisfies generated {role} policy ({})",
                    failures.join("; ")
                ));
            }
            io::Error::other(format!(
                "disk_low: no work mount meets 5 GiB and {min_free_percent}% free ({})",
                failures.join("; ")
            ))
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
            Ok((device, inode)) => roots.push(BuildRoot {
                primary: mount.join("plangraph/cargo-target"),
                writable: verify(&mount, &points, probe, true).is_ok(),
                mount,
                device,
                inode,
            }),
            Err(reason) => skipped.push(Sample {
                mount: PathBuf::from(mount.to_string_lossy().as_ref()),
                reason: Some(reason.into()),
                ..Sample::default()
            }),
        }
    }
    (roots, skipped)
}

pub fn mounted_space(mount: &Path) -> io::Result<DiskSpace> {
    mounted_space_before(mount, None, None)
}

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
    if !mount.is_absolute()
        || mount.parent().is_none()
        || mount.canonicalize()?.as_os_str() != mount.as_os_str()
    {
        return Err(io::Error::other("expected a canonical absolute mount path"));
    }
    let mut command = Command::new("mountpoint");
    if let Some(path) = command_path {
        command.env("PATH", path);
    }
    crate::host_command::output_before(
        command.args(["-q", "--"]).arg(mount),
        Duration::from_secs(5),
        deadline,
    )
    .map_err(|_| io::Error::other("work mount unavailable"))?;
    let root = worktree_root(mount);
    let metadata = root.metadata()?;
    if !metadata.is_dir()
        || root.canonicalize()? != root
        || metadata.dev() != mount.metadata()?.dev()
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
    crate::disk_runtime::disk_space(&root)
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
    runtime_disk(false)
}

/// Resolve an eligible root for a new spawn, excluding drives above the high-water mark.
pub fn spawn_disk() -> io::Result<Option<(PathBuf, DiskSpace)>> {
    runtime_disk(true)
}

/// Apply the runtime profile and normalize Windows mount spelling.
fn runtime_disk(for_spawn: bool) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    let select = if for_spawn {
        placement_disk_with_policy
    } else {
        worktree_disk_with_policy
    };
    let selected = select(
        env::var_os(WORKTREE_MOUNTS).as_deref(),
        env::var_os("PLANGRAPH_DISK_MIN_FREE_PERCENT").as_deref(),
        env::var_os(WORKTREE_POLICY).as_deref(),
        mounted_space,
    )?;
    #[cfg(windows)]
    let selected = selected
        .map(|(root, space)| -> io::Result<_> {
            let mount = root
                .ancestors()
                .nth(2)
                .ok_or_else(|| io::Error::other("work drive path unavailable"))?;
            Ok((windows::checked_root(mount)?, space))
        })
        .transpose()?;
    Ok(selected)
}

/// Resolve a mount list and percentage from host configuration using the supplied disk probe.
pub fn worktree_disk_with(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    worktree_disk_with_policy(configured, percent, None, sample)
}

/// Apply generated per-drive floors and selection to the live mount probe.
pub fn worktree_disk_with_policy(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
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
    let policy = policy
        .map(|value| DrivePolicy::parse(value, mounts.len()))
        .transpose()?;
    let (mount, space) = select_with_policy(
        &candidates,
        minimum_percent(percent, policy.is_some())?,
        policy.as_ref(),
        "worktree",
        sample,
    )?;
    Ok(Some((worktree_root(mount), space)))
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
    let path = project_root(root, project, kind)?;
    for dir in [
        path.parent().expect("project root has parent"),
        path.as_path(),
    ] {
        match std::fs::create_dir(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !dir.symlink_metadata()?.is_dir() || dir.canonicalize()? != dir {
            return Err(io::Error::other(format!(
                "checkout directory escapes host root: {}",
                dir.display()
            )));
        }
    }
    Ok(path)
}

/// Select and prepare the configured checkout directory for a source repository.
pub fn repository_directory(repo: &Path, kind: CheckoutKind) -> io::Result<Option<PathBuf>> {
    let Some((root, _)) = (if kind == CheckoutKind::Runs {
        spawn_disk()
    } else {
        worktree_disk()
    })?
    else {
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
