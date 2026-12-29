//! A receiver's effective drive rules and backing-aware measurements.
use super::{next_start_with, Drives, Intent, OneReading, Unbuilt};
use crate::{
    cargo_build_target::{self, BuildConfig, MountProbe, Placement},
    disk_runtime::DiskSpace,
    host_profile::{self, Drive, DriveRole, HostProfile},
    work_disks::{self, DRIVE_VARIABLES},
};
use std::{
    collections::HashMap,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub struct Receiver<'a> {
    env: &'a dyn Fn(&str) -> Option<OsString>,
    generated: HashMap<String, String>,
    drives: &'a [Drive],
    home: String,
    build: BuildConfig,
}

impl<'a> Receiver<'a> {
    /// Keep explicit work mounts and their rules together. Cargo retains its own precedence.
    pub fn new(
        env: &'a dyn Fn(&str) -> Option<OsString>,
        profile: Option<&'a HostProfile>,
    ) -> io::Result<Self> {
        let home = env("HOME")
            .or_else(|| env("USERPROFILE"))
            .unwrap_or_default();
        let home = home.to_string_lossy().into_owned();
        let generated = profile
            .filter(|_| env(DRIVE_VARIABLES[0]).is_none())
            .map(|p| p.env(&home, 0, &|_| None).into_iter().collect())
            .unwrap_or_default();
        Ok(Self {
            env,
            generated,
            home,
            drives: profile.map_or(&[], |p| p.drives.as_slice()),
            build: BuildConfig::local_with(env)?,
        })
    }

    /// Read the process override before any generated work rule.
    fn lookup(&self, name: &str) -> Option<OsString> {
        (self.env)(name).or_else(|| self.generated.get(name).map(Into::into))
    }

    /// Return effective mount lists in policy order.
    fn mounts(&self, build: bool) -> Vec<PathBuf> {
        if build {
            cargo_build_target::configured_mounts(self.build.mounts.as_deref())
        } else {
            work_disks::configured_list(self.lookup(DRIVE_VARIABLES[0]).as_deref())
        }
        .unwrap_or_default()
    }

    /// Apply the configured backing filesystem's free bytes to the measured guest space.
    fn space(
        &self,
        path: &Path,
        role: DriveRole,
        mut guest: DiskSpace,
        backing: &dyn Fn(&Path) -> io::Result<u64>,
    ) -> io::Result<DiskSpace> {
        if let Some(drive) = self.drives.iter().find(|drive| {
            Path::new(host_profile::expand_home(&drive.path, &self.home).trim_end_matches('/'))
                == path
        }) {
            if role == DriveRole::Build && (!drive.ssd || !drive.roles.contains(&role)) {
                return Err(io::Error::other("build mount is not an eligible SSD"));
            }
            if let Some(disk) = &drive.wsl {
                guest.free = guest.free.min(backing(Path::new(&disk.vhdx))?);
            }
        }
        Ok(guest)
    }

    /// Measure all effective mounts before selecting, or revalidate only the selected mounts.
    pub fn choose(
        &self,
        host: &str,
        unbuilt: &[Unbuilt],
        pin: Option<&Placement>,
        exact: Option<&Drives>,
        probe: &impl MountProbe,
        (work, backing): (
            impl Fn(&Path) -> io::Result<DiskSpace>,
            impl Fn(&Path) -> io::Result<u64>,
        ),
    ) -> io::Result<Drives> {
        let work = |path: &Path| self.space(path, DriveRole::Worktree, work(path)?, &backing);
        let build = |path: &Path| {
            if exact
                .is_some_and(|d| d.build.as_ref().and_then(|p| p.mount.as_deref()) != Some(path))
            {
                return Err(io::Error::other("not the reserved build mount"));
            }
            self.space(path, DriveRole::Build, probe.sample(path)?, &backing)
        };
        let work = OneReading::new(probe, work);
        let probe = OneReading::new(probe, build);
        if exact.is_none() {
            for path in self.mounts(false) {
                let _ = work.sample(&path);
            }
            for path in self.mounts(true) {
                let _ = probe.sample(&path);
            }
        }
        let pin = exact.and_then(|drives| drives.build.as_ref()).or(pin);
        let mut drives = next_start_with(
            &|key| self.lookup(key),
            unbuilt,
            pin,
            host,
            Intent::Ask,
            |path| {
                if exact.is_some_and(|d| {
                    d.work
                        .as_ref()
                        .is_none_or(|(root, _)| *root != work_disks::worktree_root(path))
                }) {
                    return Err(io::Error::other("not the reserved work mount"));
                }
                work.sample(path)
            },
            &probe,
        )?;
        if let Some(build) = &mut drives.build {
            if let Some(path) = &build.mount {
                build.free_bytes = Some(probe.sample(path)?.free);
            }
        }
        Ok(drives)
    }

    /// Record turns only after an exact capacity recheck succeeds under the admission lock.
    pub fn commit_turns(&self) -> io::Result<()> {
        let work = self.lookup(DRIVE_VARIABLES[1]);
        let work = work
            .as_deref()
            .map(|p| host_profile::drive_policy::DrivePolicy::parse(p, self.mounts(false).len()))
            .transpose()?;
        for (role, policy) in [("worktree", work), ("build", self.build.policy()?)] {
            if policy.is_some_and(|p| p.round_robin()) {
                let state = crate::cleanup_policy::site_state_from(&|key| self.lookup(key))?;
                host_profile::reserve_drive_cursor(
                    &state.join("drive-selection").join(format!("{role}.cursor")),
                )?;
            }
        }
        Ok(())
    }
}

/// Use the disk service's resolution of the actual VHDX file inside Windows storage.
pub fn backing_space(path: &Path, end: Instant) -> io::Result<u64> {
    #[cfg(target_os = "linux")]
    {
        let file = crate::disk_hygiene_drive::outer_file(path, end)?;
        let free = crate::disk_runtime::disk_space(&file)?.free;
        crate::cleanup_policy::in_time(Some(end))?;
        Ok(free)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, end);
        Err(io::Error::other("WSL backing volume unavailable"))
    }
}

pub const DISK_WINDOW: Duration = Duration::from_secs(3);
