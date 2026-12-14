//! Admission for a configured pool of mounted worktree filesystems.
use crate::{
    disk_runtime::DiskSpace,
    host_profile::{drive_policy::DrivePolicy, Selection, WORKTREE_POLICY},
};
use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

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
    if !(1..100).contains(&min_free_percent) {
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

/// Worktree roots corresponding to every configured mount, including offline mounts.
pub fn configured_roots() -> impl Iterator<Item = PathBuf> {
    configured_mounts()
        .into_iter()
        .map(|mount| worktree_root(&mount))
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

#[cfg(not(unix))]
pub fn mounted_space_before(
    _: &Path,
    _: Option<std::time::Instant>,
    _: Option<&OsStr>,
) -> io::Result<DiskSpace> {
    Err(io::Error::other("configured work mounts require Unix"))
}

/// Return the worktree root on the largest eligible disk.
pub fn worktree_disk() -> io::Result<Option<(PathBuf, DiskSpace)>> {
    worktree_disk_with_policy(
        env::var_os(WORKTREE_MOUNTS).as_deref(),
        env::var_os("PLANGRAPH_DISK_MIN_FREE_PERCENT").as_deref(),
        env::var_os(WORKTREE_POLICY).as_deref(),
        mounted_space,
    )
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
        minimum_percent(percent)?,
        policy.as_ref(),
        "worktree",
        sample,
    )?;
    Ok(Some((worktree_root(mount), space)))
}

pub(crate) fn minimum_percent(percent: Option<&OsStr>) -> io::Result<u8> {
    let percent = match percent {
        Some(value) => value
            .to_str()
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| io::Error::other("disk_low: invalid free percentage"))?,
        None => 10,
    };
    Ok(percent)
}

/// The kind of Git checkout stored under a project's host work directory.
#[derive(Clone, Copy, Debug)]
pub enum CheckoutKind {
    Runs,
    Clones,
    Trains,
    Review,
}

impl CheckoutKind {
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
    if !crate::writer_result::safe_id(project) {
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
    Ok(root.join(project.to_ascii_lowercase()).join(kind))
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
    let Some((root, _)) = worktree_disk()? else {
        return Ok(None);
    };
    let origin = crate::git::git(repo, &["remote", "get-url", "origin"]).ok();
    let project = origin
        .as_deref()
        .and_then(crate::host_profile::HostProfile::repo_of_origin)
        .or_else(|| repo.file_name().and_then(OsStr::to_str))
        .ok_or_else(|| io::Error::other("repository has no project id"))?;
    prepare_project_root(&root, project, kind).map(Some)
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
        Some(root) => builder.tempdir_in(root),
        None => builder.tempdir(),
    }
}

/// Inventory clones and linked worktrees reachable from explicit scan directories.
/// The scan follows neither directory symlinks nor Git administrative directories.
pub fn outside_work_root(root: &Path, scan: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    use std::{collections::BTreeSet, fs};
    let root = root.canonicalize()?;
    let mut pending: Vec<_> = scan
        .iter()
        .map(|path| path.canonicalize())
        .collect::<io::Result<_>>()?;
    let mut visited = BTreeSet::new();
    let mut outside = BTreeSet::new();
    while let Some(path) = pending.pop() {
        if !visited.insert(path.clone()) {
            continue;
        }
        if path
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file() || meta.is_dir())
        {
            for worktree in crate::merged_sweep::inventory(&path)? {
                match Path::new(&worktree.path).canonicalize() {
                    Ok(tree) if !tree.starts_with(&root) => {
                        outside.insert(tree);
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            if entry.file_name() != ".git" && entry.file_type()?.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(outside.into_iter().collect())
}
