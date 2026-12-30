//! Physical filesystem evidence for native work-drive selection.
use super::{system_probe, work_disks, DiskSpace, MountProbe};
use crate::{
    cargo_build_target::hygiene_drives,
    cleanup_policy::in_time,
    disk_hygiene_drive::{outer_file, windows_volume_at},
    disk_runtime::disk_space,
    host_profile::{expand_home, Drive},
    work_disks::DriveSpace,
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
const USE_MARGIN: Duration = Duration::from_secs(1);

/// Load the local profile once and leave time to use observations after the probe pass.
pub(super) fn local_sampler<F>(verify_attachment: F) -> impl Fn(&Path) -> io::Result<DriveSpace>
where
    F: Fn(&Path, &Path, Instant) -> io::Result<()> + Clone + Send + 'static,
{
    let settings = OnceCell::new();
    move |mount| {
        let (end, probe) = settings.get_or_init(|| {
            let end = Instant::now() + PASS - USE_MARGIN;
            let verify_attachment = verify_attachment.clone();
            let probe = before(end.min(Instant::now() + VISIT), move || {
                Probe::local(verify_attachment)
            });
            (end, probe)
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
    fn verify_attachment(&self, mount: &Path, file: &Path, end: Instant) -> io::Result<()>;
    fn outer(&self, file: &Path) -> io::Result<DiskSpace>;
}

impl<V: Volumes> Probe<V> {
    /// Normalize exact profile bindings without substituting another mount or file.
    fn from_drives(volumes: V, wsl: bool, home: &str, drives: Vec<Drive>) -> io::Result<Self> {
        let mut files = HashMap::new();
        for drive in drives {
            if let Some(disk) = drive.wsl {
                let mount = expand_home(&drive.path, home);
                let mount = PathBuf::from(mount.trim_end_matches('/'));
                if files.insert(mount, PathBuf::from(disk.vhdx)).is_some() {
                    return Err(io::Error::other("ambiguous WSL work backing file binding"));
                }
            }
        }
        Ok(Self {
            volumes,
            wsl,
            files: Arc::new(files),
        })
    }

    /// Bound one candidate's kernel and command reads without using the next candidate's visit.
    fn sample(&self, mount: &Path, end: Instant) -> io::Result<DriveSpace> {
        let visit = end.min(Instant::now() + VISIT);
        let probe = Self {
            volumes: self.volumes.clone(),
            wsl: self.wsl,
            files: Arc::clone(&self.files),
        };
        let mount = mount.to_owned();
        before(visit, move || probe.read(&mount, visit))
    }

    /// Verify both identities across sampling and age the reading from its first space probe.
    fn read(&self, mount: &Path, visit: Instant) -> io::Result<DriveSpace> {
        let root = work_disks::worktree_root(mount);
        let identity = (self.volumes.identity(mount)?, self.volumes.identity(&root)?);
        let expires = Instant::now() + PASS;
        let guest = self.volumes.guest(mount, visit)?.validate()?;
        let (backing, windows_guest) = match (self.wsl, self.files.get(mount)) {
            (false, _) => (None, false),
            (true, Some(binding)) => (Some(self.backing(mount, binding, visit)?), false),
            (true, None) if self.volumes.direct_windows_volume(mount)? => (None, true),
            (true, None) => {
                return Err(io::Error::other(
                    "WSL work filesystem has no configured backing file",
                ))
            }
        };
        if identity != (self.volumes.identity(mount)?, self.volumes.identity(&root)?) {
            return Err(io::Error::other(
                "work filesystem changed during measurement",
            ));
        }
        Ok(DriveSpace {
            guest,
            backing,
            windows_guest,
            expires: Some(expires),
        })
    }

    /// Check the actual attachment on both sides of the backing-space observation.
    fn backing(&self, mount: &Path, binding: &Path, end: Instant) -> io::Result<DiskSpace> {
        let file = self
            .volumes
            .resolve_backing(binding, end)
            .map_err(|error| {
                io::Error::new(error.kind(), format!("backing file unavailable: {error}"))
            })?;
        let identity = self.volumes.identity(&file)?;
        self.volumes.verify_attachment(mount, &file, end)?;
        let space = self.volumes.outer(&file)?.validate()?;
        self.volumes.verify_attachment(mount, &file, end)?;
        if self.volumes.identity(&file)? != identity {
            return Err(io::Error::other("backing file changed during measurement"));
        }
        Ok(space)
    }
}

#[derive(Clone)]
struct System<F>(F);

impl<F> Probe<System<F>>
where
    F: Fn(&Path, &Path, Instant) -> io::Result<()> + Clone + Send + 'static,
{
    /// Load exact bindings from the same local profile used for drive hygiene.
    fn local(verify_attachment: F) -> io::Result<Self> {
        let wsl = env::var_os("WSL_INTEROP").is_some_and(|value| !value.is_empty())
            || crate::wsl::is_wsl(&fs::read_to_string("/proc/sys/kernel/osrelease")?);
        let home = env::var("HOME").unwrap_or_default();
        let drives = if wsl { hygiene_drives()? } else { Vec::new() };
        Self::from_drives(System(verify_attachment), wsl, &home, drives)
    }
}

impl<F> Volumes for System<F>
where
    F: Fn(&Path, &Path, Instant) -> io::Result<()> + Clone + Send + 'static,
{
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
        Ok(windows_volume_at(&table, mount)?.as_deref() == Some(mount))
    }

    /// Reuse the deployed resolver's canonical regular-file and Windows-volume checks.
    fn resolve_backing(&self, file: &Path, end: Instant) -> io::Result<PathBuf> {
        outer_file(file, end)
    }

    /// Delegate the live attachment check to the caller's trusted verifier.
    fn verify_attachment(&self, mount: &Path, file: &Path, end: Instant) -> io::Result<()> {
        in_time(Some(end))?;
        (self.0)(mount, file, end)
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
