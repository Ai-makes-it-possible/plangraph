//! Local drive limits and outer-volume free-space readings.
use crate::{
    cleanup_policy::in_time,
    disk_hygiene::{display_path, HygieneReport},
    disk_runtime,
    host_profile::expand_home,
};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub struct DriveLimits {
    pub(super) mount: PathBuf,
    pub(super) backing: Option<PathBuf>,
    pub(super) alarm: Option<u64>,
    pub(super) cleanup: Option<u64>,
}

/// Select only local profile drives with opt-in limits.
pub fn configured() -> io::Result<Vec<DriveLimits>> {
    let home = std::env::var("HOME").unwrap_or_default();
    Ok(crate::cargo_build_target::hygiene_drives()?
        .into_iter()
        .filter(|drive| drive.alarm_free_gb.is_some() || drive.cleanup_free_gb.is_some())
        .map(|drive| DriveLimits {
            mount: PathBuf::from(expand_home(&drive.path, &home).trim_end_matches('/')),
            backing: drive.wsl.map(|disk| PathBuf::from(disk.vhdx)),
            alarm: drive.alarm_free_gb.map(|value| value << 30),
            cleanup: drive.cleanup_free_gb.map(|value| value << 30),
        })
        .collect())
}

/// Resolve the backing file from Windows into the mounted Windows filesystem.
fn outer_file(backing: &Path, end: Instant) -> io::Result<PathBuf> {
    let bytes = crate::host_command::output_before(
        Command::new("wslpath").arg("-u").arg(backing),
        Duration::from_secs(3),
        Some(end),
    )?;
    let name = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
    let file = Path::new(name.trim_end_matches(['\n', '\r'])).canonicalize()?;
    let table = fs::read("/proc/self/mountinfo")?;
    let kind = crate::proc_mounts::filesystem_type_at(&table, &file)?;
    if !file.metadata()?.is_file() || !matches!(kind.as_deref(), Some(b"9p" | b"drvfs")) {
        return Err(io::Error::other(
            "sparse disk backing file is outside a Windows volume",
        ));
    }
    Ok(file)
}

/// Use the existing space reader against the backing file for a sparse disk.
pub(super) fn read_space(
    mount: &Path,
    backing: Option<&Path>,
    end: Instant,
    sample: impl Fn(&Path) -> io::Result<u64>,
) -> io::Result<u64> {
    in_time(Some(end))?;
    let free = sample(backing.unwrap_or(mount))?;
    in_time(Some(end))?;
    Ok(free)
}

/// Refresh the measured outer rows once the pass has finished removing output.
pub fn sample_final(
    drives: &[DriveLimits],
    report: &mut HygieneReport,
    end: Instant,
    sample: &dyn Fn(&Path) -> io::Result<u64>,
) {
    for drive in drives {
        let Some(row) = report
            .outer_drives
            .iter_mut()
            .find(|row| row.mount == drive.mount)
        else {
            continue;
        };
        let result = drive.sample_with(end, sample).and_then(|free| {
            if drive.mount.metadata()?.dev() != row.device {
                return Err(io::Error::other("configured drive changed during cleanup"));
            }
            Ok(free)
        });
        row.observe(
            result.as_ref().ok().copied(),
            std::time::UNIX_EPOCH
                .elapsed()
                .unwrap_or_default()
                .as_secs(),
        );
        if let Err(error) = result {
            drive.record_error(report, error);
        }
    }
}

impl DriveLimits {
    /// Identity of the configured inner mount which bounds owned build directories.
    fn device(&self) -> io::Result<u64> {
        crate::disk_pressure::validate_work_mount(&self.mount)?;
        Ok(self.mount.metadata()?.dev())
    }

    /// Read the volume holding the backing file, or the configured native mount.
    pub(super) fn sample(&self, end: Instant) -> io::Result<u64> {
        self.sample_with(end, &|path| {
            Ok(disk_runtime::disk_space(path)?.validate()?.free)
        })
    }

    /// Sample the configured outer volume through the pass's validated space reader.
    pub(super) fn sample_with(
        &self,
        end: Instant,
        sample: &dyn Fn(&Path) -> io::Result<u64>,
    ) -> io::Result<u64> {
        let device = self.device()?;
        let backing = self
            .backing
            .as_ref()
            .map(|path| outer_file(path, end))
            .transpose()?;
        let free = read_space(&self.mount, backing.as_deref(), end, sample)?;
        if self.device()? != device {
            return Err(io::Error::other(
                "configured drive changed during measurement",
            ));
        }
        Ok(free)
    }

    /// Tell the sampler whether this setting needs a real hygiene pass, including on errors.
    pub fn needs_pass(&self, end: Instant) -> io::Result<bool> {
        let free = self.sample(end)?;
        Ok(self.alarm.is_some_and(|floor| free < floor)
            || self.cleanup.is_some_and(|floor| free < floor))
    }

    /// Record a failed outer-volume sample without treating it as available space.
    pub fn record_error(&self, report: &mut HygieneReport, error: io::Error) {
        if !report
            .kept
            .iter()
            .any(|row| row.path == self.mount && row.reason == "drive_size_unavailable")
        {
            report.keep_boundary(self.mount.clone(), "drive_size_unavailable");
        }
        report
            .summary
            .error
            .get_or_insert_with(|| self.sample_error(error).to_string());
    }

    /// Name the configured drive that could not be read.
    pub fn sample_error(&self, error: io::Error) -> io::Error {
        io::Error::new(
            error.kind(),
            format!(
                "drive {} outer free space unavailable: {error}",
                display_path(&self.mount)
            ),
        )
    }
}
