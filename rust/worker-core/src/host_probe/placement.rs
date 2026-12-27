use super::{parse_swap_in, HostProbe, ProbeVolumes};
use crate::{
    disk_runtime, work_disks,
    writer_start::{self, Unbuilt},
};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

impl HostProbe {
    /// Sample the actual next worktree and Cargo volumes without taking a drive turn.
    pub fn read_placement(
        &mut self,
        unbuilt: &[Unbuilt],
        volumes: ProbeVolumes<'_>,
        checkout: Option<&Path>,
        drive_environment: impl FnOnce() -> BTreeMap<String, String>,
    ) {
        let sample = Instant::now();
        let first = fs::read_to_string("/proc/vmstat")
            .ok()
            .and_then(|text| parse_swap_in(&text));
        self.windows_free_mb = windows_memory(self.mem_available_mb);
        let cargo_bin = std::env::var_os("CARGO_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::home_dir().map(|home| home.join(".cargo")))
            .map(|home| home.join("bin"));
        self.cargo_tools_ok = Some(
            crate::env_check::has_cli("cargo")
                || cargo_bin.is_some_and(|dir| {
                    crate::env_check::find_cli("cargo", Some(dir.as_os_str())).is_some()
                }),
        );
        if !matches!(volumes, ProbeVolumes::ResourcesOnly) {
            self.read_disks(unbuilt, volumes, checkout, drive_environment);
        }
        if let Some(first) = first {
            std::thread::sleep(Duration::from_millis(100).saturating_sub(sample.elapsed()));
            self.swap_in_pages_per_s = fs::read_to_string("/proc/vmstat")
                .ok()
                .and_then(|text| parse_swap_in(&text))
                .and_then(|current| swap_rate(first, current, sample.elapsed()));
        } else if self.swap_total_mb == 0 {
            self.swap_in_pages_per_s = Some(0.0);
        }
    }

    fn read_disks(
        &mut self,
        unbuilt: &[Unbuilt],
        volumes: ProbeVolumes<'_>,
        checkout: Option<&Path>,
        drive_environment: impl FnOnce() -> BTreeMap<String, String>,
    ) {
        let drive_environment = if work_disks::DRIVE_VARIABLES
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            BTreeMap::new()
        } else {
            drive_environment()
        };
        let lookup = |key: &str| {
            std::env::var_os(key).or_else(|| drive_environment.get(key).map(Into::into))
        };
        match volumes {
            ProbeVolumes::Checkout(path) => self.read_checkout(path),
            ProbeVolumes::SeatWorkRoot => self.read_seat_work_disk(&lookup),
            _ => self.read_configured_work_disk(unbuilt, checkout, &drive_environment),
        }
        if let Ok(Some(build)) = writer_start::preview_build(&lookup, unbuilt, &self.host_id) {
            if let Some(mount) = build.mount {
                self.cargo_drive = Some(mount.to_string_lossy().into_owned());
                self.cargo_free_bytes = build.free_bytes;
            }
        }
    }

    /// Measure the managed seat work root and report a confirmed policy shortfall.
    fn read_seat_work_disk(&mut self, lookup: &impl Fn(&str) -> Option<std::ffi::OsString>) {
        let deadline = Instant::now() + Duration::from_secs(2);
        match work_disks::preview_worktree_disk(lookup, |mount| {
            work_disks::mounted_space_before(mount, Some(deadline), None)
        }) {
            Ok(Some(disk)) => {
                self.work_drive = Some(disk.root.to_string_lossy().into_owned());
                self.work_free_bytes = Some(disk.space.free);
                self.work_floor_bytes = Some(disk.required_free);
            }
            Err(error) if error.kind() == std::io::ErrorKind::StorageFull => {
                self.work_disk_refusal = Some(format!("work disk: {error}"));
            }
            _ => {}
        }
    }

    fn read_configured_work_disk(
        &mut self,
        unbuilt: &[Unbuilt],
        checkout: Option<&Path>,
        drive_environment: &BTreeMap<String, String>,
    ) {
        let deadline = Instant::now() + Duration::from_secs(2);
        match work_disks::next_writer_drive(
            || drive_environment.clone(),
            unbuilt,
            |mount| work_disks::mounted_space_before(mount, Some(deadline), None),
        ) {
            Ok(Some(drive)) => {
                self.work_drive = Some(drive.mount.to_string_lossy().into_owned());
                self.work_free_bytes = Some(drive.space.free);
                self.work_floor_bytes = Some(drive.required_free);
            }
            Ok(None) => {
                if let Some(checkout) = checkout {
                    self.read_checkout(checkout);
                }
            }
            Err(_) => {}
        }
    }

    /// Sample the checkout's filesystem when the launch uses a pinned directory.
    pub fn read_checkout(&mut self, checkout: &Path) {
        self.work_drive = Some(checkout.to_string_lossy().into_owned());
        self.work_floor_bytes = None;
        self.work_free_bytes = disk_runtime::disk_space(checkout)
            .ok()
            .map(|space| space.free);
    }
}

/// A session may require the Windows physical memory behind its WSL guest.
fn windows_memory(native_free_mb: u64) -> Option<u64> {
    if cfg!(windows) {
        return Some(native_free_mb);
    }
    std::env::var_os("WSL_DISTRO_NAME")?;
    let mut command = Command::new("powershell.exe");
    command.stdin(Stdio::null()).args([
        "-NoProfile",
        "-Command",
        "(Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory",
    ]);
    let bytes = crate::host_command::output(&mut command, Duration::from_secs(1)).ok()?;
    let kb = String::from_utf8_lossy(&bytes)
        .replace('\0', "")
        .trim()
        .parse::<u64>()
        .ok()?;
    Some(kb / 1024)
}

/// Compute a rate from two fresh samples; a reset never looks like zero swap.
fn swap_rate(first: u64, second: u64, elapsed: Duration) -> Option<f64> {
    let seconds = elapsed.as_secs_f64();
    (seconds > 0.0 && elapsed <= Duration::from_secs(5))
        .then(|| {
            second
                .checked_sub(first)
                .map(|delta| delta as f64 / seconds)
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rate calculation refuses decreasing counters and invalid sample intervals.
    #[test]
    fn fresh_swap_rate_rejects_resets_and_invalid_intervals() {
        let second = Duration::from_secs(1);
        assert_eq!(swap_rate(10, 12, second), Some(2.0));
        assert_eq!(swap_rate(10, 9, second), None);
        assert_eq!(swap_rate(10, 12, Duration::ZERO), None);
        assert_eq!(swap_rate(10, 12, Duration::from_secs(6)), None);
    }
}
