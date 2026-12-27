//! Local drive limits and outer-volume free-space readings.
use crate::{
    cleanup_policy::in_time,
    disk_hygiene::{display_path, Device, HygieneReport, KeptPath},
    disk_runtime,
    host_profile::expand_home,
};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        mpsc::{self, RecvTimeoutError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const SPACE_PROBE_FOR: Duration = Duration::from_secs(3);

#[derive(Clone)]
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
        SPACE_PROBE_FOR,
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

/// Sample outer volumes independently within one window reserved for final reads.
pub fn sample_final(
    drives: &[DriveLimits],
    report: &mut HygieneReport,
    deadline: Instant,
    sample: impl Fn(&Path) -> io::Result<u64> + Send + Sync + 'static,
) {
    if drives.is_empty() {
        return;
    }
    let end = deadline.min(Instant::now() + SPACE_PROBE_FOR);
    let (send, receive) = mpsc::channel();
    let sample = Arc::new(sample);
    let mut readings: Vec<_> = drives.iter().map(|_| None).collect();
    // A filesystem read can block in the kernel, so each drive has a separate worker.
    for (index, drive) in drives.iter().cloned().enumerate() {
        if Instant::now() >= end {
            break;
        }
        let send = send.clone();
        let sample = Arc::clone(&sample);
        if let Err(error) = thread::Builder::new()
            .name("hygiene-final-space".into())
            .spawn(move || {
                let reading = drive.sample_volume(end, &*sample);
                if Instant::now() < end {
                    let _ = send.send((index, reading));
                }
            })
        {
            readings[index] = Some(Err(error));
        }
    }
    drop(send);
    let missing = loop {
        match receive.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok((index, reading)) => readings[index] = Some(reading),
            Err(RecvTimeoutError::Disconnected) if Instant::now() < end => {
                break io::ErrorKind::BrokenPipe;
            }
            Err(_) => break io::ErrorKind::TimedOut,
        }
    };
    for (drive, reading) in drives.iter().zip(readings) {
        drive.record_final(report, reading.unwrap_or_else(|| Err(missing.into())));
    }
}

impl DriveLimits {
    /// Update the final reading and retain the last valid sample when the probe times out.
    fn record_final(&self, report: &mut HygieneReport, measured: io::Result<(u64, u64)>) {
        let row = report
            .outer_drives
            .iter_mut()
            .find(|row| row.mount == self.mount);
        let (row, result) = match (row, measured) {
            (Some(row), measured) => {
                let result = measured.and_then(|(device, free)| {
                    if device != row.device {
                        return Err(io::Error::other("configured drive changed during cleanup"));
                    }
                    Ok(free)
                });
                (row, result)
            }
            (None, Ok((device, free))) => {
                let row = Device::new(device, self.mount.clone(), None, self.thresholds());
                (report.outer_drives.push_mut(row), Ok(free))
            }
            (None, Err(error)) => {
                self.record_sample_failure(report, None, error);
                return;
            }
        };
        if !matches!(&result, Err(error) if error.kind() == io::ErrorKind::TimedOut) {
            row.observe(
                result.as_ref().ok().copied(),
                std::time::UNIX_EPOCH
                    .elapsed()
                    .unwrap_or_default()
                    .as_secs(),
            );
        }
        let device = row.device;
        if let Err(error) = result {
            self.record_sample_failure(report, Some(device), error);
        }
    }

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
        self.sample_volume(end, sample).map(|(_, free)| free)
    }

    /// Pair the reading with the verified identity of the inner mount.
    fn sample_volume(
        &self,
        end: Instant,
        sample: &dyn Fn(&Path) -> io::Result<u64>,
    ) -> io::Result<(u64, u64)> {
        in_time(Some(end))?;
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
        in_time(Some(end))?;
        Ok((device, free))
    }

    /// Tell the sampler whether this setting needs a real hygiene pass, including on errors.
    pub fn needs_pass(&self, end: Instant) -> io::Result<bool> {
        let free = self.sample(end)?;
        Ok(self.alarm.is_some_and(|floor| free < floor)
            || self.cleanup.is_some_and(|floor| free < floor))
    }

    /// Record a failed outer-volume sample without treating it as available space.
    pub fn record_error(&self, report: &mut HygieneReport, error: io::Error) {
        let device = self.mount.metadata().ok().map(|meta| meta.dev());
        self.record_sample_failure(report, device, error);
    }

    /// Record an unavailable or missed reading without touching the filesystem.
    fn record_sample_failure(
        &self,
        report: &mut HygieneReport,
        device: Option<u64>,
        error: io::Error,
    ) {
        report.summary.alarm = true;
        let reason = if error.kind() == io::ErrorKind::TimedOut {
            "drive_size_not_sampled"
        } else {
            report
                .summary
                .error
                .get_or_insert_with(|| self.sample_error(error).to_string());
            "drive_size_unavailable"
        };
        if !report
            .kept
            .iter()
            .any(|row| row.path == self.mount && row.reason == reason)
        {
            report.kept.push(KeptPath {
                device,
                path: self.mount.clone(),
                bytes: None,
                bytes_is_lower_bound: false,
                reason,
            });
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A stalled outer read must leave enough time to publish a normal receipt.
    #[test]
    fn three_slow_drives_share_one_final_receipt_limit() {
        let state = tempfile::tempdir().unwrap();
        let drives = ["/dev", "/proc", "/sys"].map(|mount| DriveLimits {
            mount: mount.into(),
            backing: None,
            alarm: Some(1),
            cleanup: None,
        });
        let mut report = HygieneReport::new(Duration::ZERO, false);
        for drive in &drives[..2] {
            let mut row = Device::new(
                drive.device().unwrap(),
                drive.mount.clone(),
                Some(10),
                drive.thresholds(),
            );
            row.end_free_bytes = Some(10);
            report.outer_drives.push(row);
        }
        let start = Instant::now();
        // A short remaining window leaves room for the receipt's two filesystem writes.
        let deadline = start + Duration::from_millis(500);
        sample_final(&drives, &mut report, deadline, |_| {
            std::thread::sleep(SPACE_PROBE_FOR + Duration::from_secs(1));
            Ok(10)
        });
        assert!(start.elapsed() < Duration::from_secs(2));
        let (receipt, queued) = report.persist(state.path(), || Ok("fixture".into()));
        receipt.unwrap();
        queued.unwrap();
        assert!(state.path().join("disk-hygiene.json").is_file());
        assert!(
            start.elapsed() < SPACE_PROBE_FOR + Duration::from_secs(1),
            "receipt took {:?}",
            start.elapsed()
        );
        let receipt = fs::read(state.path().join("disk-hygiene.json")).unwrap();
        let receipt: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
        assert_eq!(receipt["partial"], false);
        assert_eq!(receipt["alarm"], true);
        assert_eq!(receipt["error"], serde_json::Value::Null);
        for drive in &drives {
            assert!(receipt["kept"].as_array().unwrap().iter().any(|row| {
                row["path"] == drive.mount.to_str().unwrap()
                    && row["reason"] == "drive_size_not_sampled"
            }));
        }
        assert!(report
            .outer_drives
            .iter()
            .all(|row| row.end_free_bytes == Some(10)));
    }

    /// A stalled first probe cannot hide later samples, earlier pressure, or zero progress.
    #[test]
    fn final_probes_keep_mount_readings_and_zero_progress_when_one_stalls() {
        let drives = ["/dev", "/proc", "/sys"].map(|mount| DriveLimits {
            mount: mount.into(),
            backing: None,
            alarm: Some(20),
            cleanup: Some(30),
        });
        let [slow, middle, fast] = &drives;
        let device = slow.device().unwrap();
        let mut report = HygieneReport::new(Duration::ZERO, false);
        report.outer_drive_mounts = drives.iter().map(|drive| drive.mount.clone()).collect();
        let mut row = Device::new(device, slow.mount.clone(), Some(5), slow.thresholds());
        row.end_free_bytes = Some(7);
        report.outer_drives.push(row);
        let mut inner = Device::new(device, slow.mount.clone(), Some(4), slow.thresholds());
        inner.end_free_bytes = Some(4);
        report.devices.insert(device, inner);

        sample_final(
            &drives,
            &mut report,
            Instant::now() + Duration::from_secs(1),
            |path| match path.to_str().unwrap() {
                "/dev" => {
                    thread::sleep(SPACE_PROBE_FOR + Duration::from_secs(1));
                    Ok(99)
                }
                "/proc" => {
                    thread::sleep(Duration::from_millis(50));
                    Ok(31)
                }
                "/sys" => Ok(43),
                mount => panic!("unexpected mount {mount}"),
            },
        );
        for (drive, free) in [(middle, 31), (fast, 43), (slow, 7)] {
            let row = report
                .outer_drives
                .iter()
                .find(|row| row.mount == drive.mount)
                .unwrap();
            assert_eq!(row.device, drive.device().unwrap());
            assert_eq!(row.end_free_bytes, Some(free), "{}", drive.mount.display());
        }
        assert!(report.summary.alarm, "{report:?}");
        assert_eq!(report.kept.len(), 1, "{report:?}");
        assert_eq!(report.kept[0].path, slow.mount);
        assert_eq!(report.kept[0].reason, "drive_size_not_sampled");
        let alerts = report.pressure_events();
        assert!(
            alerts.iter().any(|alert| {
                alert["outer_drive"] == true
                    && alert["mount"] == "/dev"
                    && alert["end_free_bytes"] == 7
            }),
            "{alerts:?}"
        );
        assert_eq!(
            report.summary.error.as_deref(),
            Some("disk hygiene zero progress on /dev")
        );
    }
}
