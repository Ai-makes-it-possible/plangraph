//! High-water admission on host-profile work drives.

use super::{
    configured_list,
    demand::{gigabytes, start_demand, HIGH_WATER_FREE_PERCENT},
    mounted_space, prepare_project_root,
    reading::drive_rules,
    select_with_policy, worktree_root, CheckoutKind, DiskSpace, Selection, DRIVE_VARIABLES,
};
use crate::host_profile::drive_policy::Choice;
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

/// A read-only inventory for one mount role, in host policy order.
#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct VolumeSet {
    selection: Selection,
    #[serde(default)]
    cursor: u64,
    volumes: Vec<Volume>,
}

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub(crate) struct Volume {
    pub path: PathBuf,
    ssd: bool,
    pub floor: u64,
    guest_free: Option<u64>,
    backing_free: Option<u64>,
    error: Option<String>,
}

impl Volume {
    /// A full, unavailable or non-SSD build volume cannot be selected.
    pub(crate) fn free(&self, build: bool) -> Option<u64> {
        let guest = self.guest_free?;
        let free = guest.min(self.backing_free.unwrap_or(guest));
        (free > 0 && free >= self.floor && self.error.is_none() && (!build || self.ssd))
            .then_some(free)
    }
}

impl VolumeSet {
    /// Sample all configured mounts of this role before applying its selection policy.
    pub(crate) fn measure(
        profile: &crate::host_profile::HostProfile,
        home: &str,
        role: crate::host_profile::DriveRole,
        unbuilt: &[crate::writer_start::Unbuilt],
        state: &Path,
    ) -> io::Result<Self> {
        use crate::{
            cargo_build_target::{BuildMountProbe, MountProbe},
            host_profile::{
                drive_policy::{free_share, read_drive_cursor},
                DriveRole,
            },
            writer_start::{writers_on, Role},
        };
        let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let build = role == DriveRole::Build;
        let probes = BuildMountProbe;
        #[cfg(not(windows))]
        let points = probes.mount_points();
        let selection = profile.rule(role);
        let cursor = if selection == Selection::RoundRobin {
            read_drive_cursor(
                &state
                    .join("drive-selection")
                    .join(format!("{}.cursor", role.name())),
            )?
        } else {
            0
        };
        let percent = env::var_os("PLANGRAPH_DISK_MIN_FREE_PERCENT");
        let share = free_share(percent.as_deref(), true, true)?;
        let drives = profile.drives_for(role);
        let mounts: Vec<_> = drives.iter().map(|drive| drive_path(drive, home)).collect();
        let volumes = drives
            .into_iter()
            .zip(&mounts)
            .map(|(drive, mount)| {
                let mut volume = Volume {
                    path: mount.clone(),
                    ssd: drive.ssd,
                    floor: drive.min_free_gb << 30,
                    ..Volume::default()
                };
                let result = (|| -> io::Result<()> {
                    if build && !drive.ssd {
                        return Err(io::Error::other("SSD required for build"));
                    }
                    let space = if build {
                        #[cfg(not(windows))]
                        crate::cargo_build_target::verify(mount, &points, &probes, true)
                            .map_err(io::Error::other)?;
                        #[cfg(windows)]
                        crate::disk_runtime_windows::fixed_drive(mount)?;
                        probes.sample(mount)?
                    } else {
                        super::mounted_space_before(mount, Some(end), None)?
                    };
                    volume.guest_free = Some(space.free);
                    if let Some(disk) = &drive.wsl {
                        volume.backing_free = Some(backing_free(disk, end)?);
                    }
                    let writer_role = if build { Role::Build } else { Role::Work };
                    volume.floor = share.required_free(space, volume.floor).max(start_demand(
                        space.total,
                        writers_on(unbuilt, &mounts, mount, writer_role),
                        HIGH_WATER_FREE_PERCENT,
                    ));
                    Ok(())
                })();
                volume.error = result.err().map(|error| error.to_string());
                volume
            })
            .collect();
        Ok(Self {
            selection,
            cursor,
            volumes,
        })
    }

    /// Sample the registered checkout when there is no managed work mount.
    pub(crate) fn checkout(path: PathBuf) -> Self {
        let space = crate::disk_runtime::disk_space(&path);
        let volume = Volume {
            path,
            floor: super::MIN_FREE_BYTES,
            guest_free: space.as_ref().ok().map(|space| space.free),
            error: space.err().map(|error| error.kind().to_string()),
            ..Volume::default()
        };
        Self {
            volumes: vec![volume],
            ..Self::default()
        }
    }

    /// Choose through the existing role rule without advancing its cursor.
    pub(crate) fn select(&self, build: bool) -> Option<&Volume> {
        let eligible: Vec<_> = self
            .volumes
            .iter()
            .map(|volume| volume.free(build))
            .collect();
        self.selection
            .choose(&eligible, self.cursor)
            .map(|i| &self.volumes[i])
    }

    /// Retain only the filesystem already chosen by the target's reservation policy.
    pub(crate) fn bind(&mut self, path: Option<&Path>, work: bool) {
        self.volumes.retain(|volume| match (path, work) {
            (Some(path), true) => super::worktree_root(&volume.path) == path,
            (Some(path), false) => volume.path == path,
            (None, _) => false,
        });
    }
}

/// Resolve a configured virtual disk's Windows volume and require a mounted backing filesystem.
fn backing_free(disk: &crate::host_profile::WslDisk, end: std::time::Instant) -> io::Result<u64> {
    use crate::cargo_build_target::{BuildMountProbe, MountProbe};
    use std::{process::Command, time::Duration};
    let root = &disk.vhdx[..3]; // The host profile validates an ASCII drive root.
    let linux = crate::host_command::output_before(
        Command::new("wslpath").args(["-u", root]),
        Duration::from_secs(1),
        Some(end),
    )
    .map_err(|_| io::Error::other("backing volume path unavailable"))?;
    let linux = std::str::from_utf8(&linux).map_err(io::Error::other)?;
    let path = Path::new(linux.trim());
    let backing = path.canonicalize()?;
    let mounts = BuildMountProbe.mount_points()?;
    if !path.is_absolute() || backing.parent().is_none() || !mounts.contains(&backing) {
        return Err(io::Error::other("backing volume not mounted"));
    }
    crate::disk_runtime::disk_space(&backing).map(|space| space.free)
}

/// Expand drive paths as the existing host profile environment does.
fn drive_path(drive: &crate::host_profile::Drive, home: &str) -> PathBuf {
    if let Some(letter) = crate::host_profile::windows_drive_letter(&drive.path) {
        return PathBuf::from(format!("{}:/", char::from(letter)));
    }
    PathBuf::from(crate::host_profile::expand_home(&drive.path, home).trim_end_matches('/'))
}
