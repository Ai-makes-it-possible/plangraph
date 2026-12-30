//! Physical filesystem evidence for native work-drive selection.
use super::{system_probe, work_disks, DiskSpace, MountProbe};
use crate::{
    cargo_build_target::hygiene_drives, cleanup_policy::in_time, disk_hygiene_drive::outer_file,
    disk_runtime::disk_space, host_profile::expand_home, work_disks::DriveSpace,
};
use std::{
    cell::OnceCell,
    collections::HashMap,
    env, fs, io,
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

const PASS: Duration = Duration::from_secs(5);
const VISIT: Duration = Duration::from_secs(2);

/// A start loads the local profile once, on the first configured work-drive visit.
pub(super) fn local_sampler() -> impl Fn(&Path) -> io::Result<DriveSpace> {
    let settings = OnceCell::new();
    move |mount| {
        let (end, probe) = settings.get_or_init(|| {
            let end = Instant::now() + PASS;
            (end, before(end.min(Instant::now() + VISIT), Probe::local))
        });
        let probe = probe.as_ref().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("work drive settings unavailable: {error}"),
            )
        })?;
        probe.sample(mount, *end)
    }
}

struct Probe<V> {
    volumes: V,
    wsl: bool,
    files: Arc<HashMap<PathBuf, PathBuf>>,
}

trait Volumes: Clone + Send + 'static {
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)>;
    fn guest(&self, mount: &Path, end: Instant) -> io::Result<DiskSpace>;
    fn direct_windows_volume(&self, mount: &Path) -> io::Result<bool>;
    fn resolve_backing(&self, file: &Path, end: Instant) -> io::Result<PathBuf>;
    fn outer(&self, file: &Path) -> io::Result<DiskSpace>;
}

impl<V: Volumes> Probe<V> {
    /// Bound one candidate's kernel and command reads without using the next candidate's visit.
    fn sample(&self, mount: &Path, end: Instant) -> io::Result<DriveSpace> {
        let visit = end.min(Instant::now() + VISIT);
        let probe = Self {
            volumes: self.volumes.clone(),
            wsl: self.wsl,
            files: Arc::clone(&self.files),
        };
        let mount = mount.to_owned();
        before(visit, move || probe.read(&mount, visit, end))
    }

    /// Verify both identities across sampling and keep the sizes separate for their own floors.
    fn read(&self, mount: &Path, visit: Instant, end: Instant) -> io::Result<DriveSpace> {
        let root = work_disks::worktree_root(mount);
        let identity = (self.volumes.identity(mount)?, self.volumes.identity(&root)?);
        let guest = self.volumes.guest(mount, visit)?.validate()?;
        let backing = self.backing(mount, visit)?;
        if identity != (self.volumes.identity(mount)?, self.volumes.identity(&root)?) {
            return Err(io::Error::other(
                "work filesystem changed during measurement",
            ));
        }
        Ok(DriveSpace {
            guest,
            backing,
            expires: Some(end),
        })
    }

    /// An exact WSL binding requires its own volume reading. Direct Windows mounts already
    /// supply Windows space through the guest reading.
    fn backing(&self, mount: &Path, end: Instant) -> io::Result<Option<DiskSpace>> {
        if !self.wsl {
            return Ok(None);
        }
        let Some(binding) = self.files.get(mount) else {
            return if self.volumes.direct_windows_volume(mount)? {
                Ok(None)
            } else {
                Err(io::Error::other(
                    "WSL work filesystem has no configured backing file",
                ))
            };
        };
        let file = self
            .volumes
            .resolve_backing(binding, end)
            .map_err(|error| {
                io::Error::new(error.kind(), format!("backing file unavailable: {error}"))
            })?;
        let identity = self.volumes.identity(&file)?;
        let space = self.volumes.outer(&file)?.validate()?;
        if self.volumes.identity(&file)? != identity {
            return Err(io::Error::other("backing file changed during measurement"));
        }
        Ok(Some(space))
    }
}

#[derive(Clone, Copy)]
struct System;

impl Probe<System> {
    /// Load exact bindings from the same local profile used for drive hygiene.
    fn local() -> io::Result<Self> {
        let wsl = env::var_os("WSL_INTEROP").is_some_and(|value| !value.is_empty())
            || crate::wsl::is_wsl(&fs::read_to_string("/proc/sys/kernel/osrelease")?);
        let mut files = HashMap::new();
        if wsl {
            let home = env::var("HOME").unwrap_or_default();
            for drive in hygiene_drives()? {
                if let Some(disk) = drive.wsl {
                    let mount = expand_home(&drive.path, &home);
                    let mount = PathBuf::from(mount.trim_end_matches('/'));
                    if files.insert(mount, PathBuf::from(disk.vhdx)).is_some() {
                        return Err(io::Error::other("ambiguous WSL work backing file binding"));
                    }
                }
            }
        }
        Ok(Self {
            volumes: System,
            wsl,
            files: Arc::new(files),
        })
    }
}

impl Volumes for System {
    /// Read device and inode from the same probe used by build admission.
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        system_probe().identity(path)
    }

    /// Require a verified mount with a worktree root writable on that filesystem.
    fn guest(&self, mount: &Path, end: Instant) -> io::Result<DiskSpace> {
        work_disks::mounted_space_before(mount, Some(end), None)
    }

    /// Accept a Windows filesystem type only from the exact mounted work drive.
    fn direct_windows_volume(&self, mount: &Path) -> io::Result<bool> {
        let table = fs::read("/proc/self/mountinfo")?;
        let rows = crate::proc_mounts::mount_filesystems(&table)?;
        let row = crate::proc_mounts::mount_at(&rows, mount)
            .filter(|row| row.mount.point == mount)
            .ok_or_else(|| io::Error::other("work mount unavailable in mount inventory"))?;
        Ok(matches!(row.kind, Some(b"9p" | b"drvfs")))
    }

    /// Reuse the deployed resolver's canonical regular-file and Windows-volume checks.
    fn resolve_backing(&self, file: &Path, end: Instant) -> io::Result<PathBuf> {
        outer_file(file, end)
    }

    /// Read available bytes and total capacity on the verified backing filesystem.
    fn outer(&self, file: &Path) -> io::Result<DiskSpace> {
        disk_space(file)
    }
}

/// Bound filesystem calls that may wait in the kernel and discard replies after the deadline.
fn before<T: Send + 'static>(
    end: Instant,
    read: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let expired = || {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "work drive sampling deadline expired",
        )
    };
    in_time(Some(end)).map_err(|_| expired())?;
    let (send, receive) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("writer-work-drive".into())
        .spawn(move || {
            if in_time(Some(end)).is_ok() {
                let _ = send.send(read());
            }
        })?;
    let answer = receive.recv_timeout(end.saturating_duration_since(Instant::now()));
    in_time(Some(end)).map_err(|_| expired())?;
    answer.map_err(|error| match error {
        mpsc::RecvTimeoutError::Timeout => expired(),
        mpsc::RecvTimeoutError::Disconnected => io::Error::other("work drive probe stopped"),
    })?
}

#[cfg(test)]
mod tests;
