//! Local drive limits and outer-volume free-space readings.
use crate::{
    cleanup_policy::in_time,
    disk_hygiene::{display_path, Device, HygieneReport, KeptPath, OuterDriveProbeFailure},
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
    time::{Duration, Instant, UNIX_EPOCH},
};

const SPACE_PROBE_FOR: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct DriveLimits {
    pub(super) mount: PathBuf,
    pub(super) backing: Option<PathBuf>,
    pub(super) alarm: Option<u64>,
    pub(super) cleanup: Option<u64>,
}

/// Free space observed on the outer volume of a verified inner device.
struct VolumeReading {
    device: u64,
    free: u64,
    observed_at: u64,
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
pub(crate) fn outer_file(backing: &Path, end: Instant) -> io::Result<PathBuf> {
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
    /// Record a final reading or mark the earlier sample as historical after a timeout.
    fn record_final(&self, report: &mut HygieneReport, measured: io::Result<VolumeReading>) {
        let row = report
            .outer_drives
            .iter_mut()
            .find(|row| row.mount == self.mount);
        let measured = measured.and_then(|reading| {
            if row.as_ref().is_some_and(|row| reading.device != row.device) {
                return Err(io::Error::other("configured drive changed during cleanup"));
            }
            Ok(reading)
        });
        let (row, reading) = match (row, measured) {
            (Some(row), Ok(reading)) => (row, reading),
            (None, Ok(reading)) => {
                let row = Device::new(reading.device, self.mount.clone(), None, self.thresholds());
                (report.outer_drives.push_mut(row), reading)
            }
            (row, Err(error)) => {
                let timed_out = error.kind() == io::ErrorKind::TimedOut;
                let (device, last_free_bytes, observed_at) =
                    row.map_or((None, None, None), |row| {
                        let (free, at) = row.take_observation().filter(|_| timed_out).unzip();
                        (Some(row.device), free, at)
                    });
                self.record_sample_failure(report, device, error);
                let failure = OuterDriveProbeFailure {
                    mount: self.mount.clone(),
                    device,
                    timed_out,
                    last_free_bytes,
                    observed_at,
                };
                report.outer_drive_probe_failures.push(failure);
                return;
            }
        };
        row.observe(Some(reading.free), reading.observed_at);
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
        self.sample_volume(end, sample).map(|reading| reading.free)
    }

    /// Timestamp the space reading before checking the inner mount's identity again.
    fn sample_volume(
        &self,
        end: Instant,
        sample: &dyn Fn(&Path) -> io::Result<u64>,
    ) -> io::Result<VolumeReading> {
        in_time(Some(end))?;
        let device = self.device()?;
        let backing = self
            .backing
            .as_ref()
            .map(|path| outer_file(path, end))
            .transpose()?;
        let free = read_space(&self.mount, backing.as_deref(), end, sample)?;
        let observed_at = UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
        if self.device()? != device {
            return Err(io::Error::other(
                "configured drive changed during measurement",
            ));
        }
        in_time(Some(end))?;
        Ok(VolumeReading {
            device,
            free,
            observed_at,
        })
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
    use serde_json::{json, Value};

    /// A stalled outer read must leave enough time to publish a normal receipt.
    #[test]
    fn three_slow_drives_share_one_final_receipt_limit() {
        let state = tempfile::tempdir().unwrap();
        let drives = ["/dev", "/proc", "/sys"].map(|mount| DriveLimits {
            mount: mount.into(),
            backing: None,
            alarm: None,
            cleanup: Some(1),
        });
        let mut report = HygieneReport::new(Duration::ZERO, false);
        for drive in &drives[..2] {
            let mut row = Device::new(
                drive.device().unwrap(),
                drive.mount.clone(),
                Some(10),
                drive.thresholds(),
            );
            row.observe(Some(10), 123);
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
        let bytes = receipt.unwrap();
        queued.unwrap();
        assert!(state.path().join("disk-hygiene.json").is_file());
        let elapsed = start.elapsed();
        let limit = SPACE_PROBE_FOR + Duration::from_secs(1);
        assert!(elapsed < limit, "{elapsed:?}");
        let receipt: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(receipt["partial"], false);
        assert_eq!(receipt["alarm"], true);
        assert_eq!(receipt["error"], Value::Null);
        let summary = crate::disk_runtime::hygiene_summary(state.path(), &bytes).unwrap();
        let summary: Value = serde_json::from_str(&summary).unwrap();
        let mounts = json!(["/dev", "/proc", "/sys"]);
        assert_eq!(summary["outer_drive_probe_failures"], mounts);
        let outbox = state.path().join("watchdog/outbox");
        assert_eq!(fs::read_dir(outbox).unwrap().count(), drives.len());
        for drive in &drives {
            assert!(receipt["kept"].as_array().unwrap().iter().any(|row| {
                row["path"] == drive.mount.to_str().unwrap()
                    && row["reason"] == "drive_size_not_sampled"
            }));
        }
        assert!(report
            .outer_drives
            .iter()
            .all(|row| row.end_free_bytes.is_none()));
    }

    /// A stalled first probe leaves later samples, historical free space and zero progress visible.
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
        row.observe(Some(7), 123);
        report.outer_drives.push(row);
        let mut inner = Device::new(device, slow.mount.clone(), Some(4), slow.thresholds());
        inner.end_free_bytes = Some(4);
        report.devices.insert(device, inner);

        let before = UNIX_EPOCH.elapsed().unwrap().as_secs();
        sample_final(
            &drives,
            &mut report,
            Instant::now() + Duration::from_secs(2),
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
        let after = UNIX_EPOCH.elapsed().unwrap().as_secs();
        for (drive, free) in [(middle, Some(31)), (fast, Some(43)), (slow, None)] {
            let row = report
                .outer_drives
                .iter()
                .find(|row| row.mount == drive.mount)
                .unwrap();
            assert_eq!(row.device, drive.device().unwrap());
            assert_eq!(row.end_free_bytes, free, "{}", drive.mount.display());
        }
        assert!(report.summary.alarm, "{report:?}");
        assert_eq!(report.kept.len(), 1, "{report:?}");
        assert_eq!(report.kept[0].path, slow.mount);
        assert_eq!(report.kept[0].reason, "drive_size_not_sampled");
        let alerts = report.pressure_events();
        let failure = alerts.iter().find(|row| row["outer_drive"] == true);
        let failure = failure.unwrap();
        assert_eq!(failure["rule"], "disk-hygiene-outer-probe-failed");
        let receipt = report.report_json().unwrap();
        for row in [failure, &receipt["outer_drive_probe_failures"][0]] {
            assert_eq!(row["mount"], "/dev");
            assert_eq!(row["timed_out"], true);
            assert_eq!(row["last_free_bytes"], 7);
            assert_eq!(row["observed_at"], 123);
            assert!(row.get("end_free_bytes").is_none());
        }
        assert_eq!(
            report.summary.error.as_deref(),
            Some("disk hygiene zero progress on /dev")
        );
        for drive in [middle, fast] {
            let row = report
                .outer_drives
                .iter_mut()
                .find(|row| row.mount == drive.mount)
                .unwrap();
            let (_, observed_at) = row.take_observation().unwrap();
            assert!(
                (before..after).contains(&observed_at),
                "{}: {observed_at} must precede collection at {after}",
                drive.mount.display()
            );
        }
    }
}
