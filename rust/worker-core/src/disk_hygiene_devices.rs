//! Select the real device behind each cleanup boundary and label its pressure readings.
use super::{Candidate, Device, HygieneReport, Layout};
use crate::{disk_hygiene::Thresholds, disk_runtime::DiskSpace, proc_mounts};
use std::{
    collections::BTreeSet,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// The byte thresholds as the command line stated them; an absent one is built in.
#[derive(Clone, Copy, Default)]
pub struct StatedThresholds {
    pub alarm_free_bytes: Option<u64>,
    pub cleanup_free_bytes: Option<u64>,
}

impl From<Thresholds> for StatedThresholds {
    /// Both values count as stated.
    fn from(all: Thresholds) -> Self {
        Self {
            alarm_free_bytes: Some(all.alarm_free_bytes),
            cleanup_free_bytes: Some(all.cleanup_free_bytes),
        }
    }
}

impl StatedThresholds {
    /// The stated values, with `built_in` in place of each absent one.
    pub fn or(self, built_in: Thresholds) -> Thresholds {
        Thresholds {
            alarm_free_bytes: self.alarm_free_bytes.unwrap_or(built_in.alarm_free_bytes),
            cleanup_free_bytes: self
                .cleanup_free_bytes
                .unwrap_or(built_in.cleanup_free_bytes),
        }
    }

    /// Resolve for one filesystem; an absent value is the built-in one of that filesystem.
    pub fn for_filesystem(self, total: u64) -> Thresholds {
        self.or(Thresholds::built_in_for(total))
            .for_filesystem(total)
    }
}

impl Layout<'_> {
    /// Sample each filesystem once. A pseudo mount participates only with owned cleanup trees.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sample_cleanup_devices(
        &self,
        found: &[Candidate],
        mut owned_devices: BTreeSet<u64>,
        builds: &[crate::cargo_build_target::BuildRoot],
        writer_roots: &[PathBuf],
        state: Option<&Path>,
        report: &mut HygieneReport,
        thresholds: StatedThresholds,
        sample: impl Fn(&Path) -> io::Result<DiskSpace>,
    ) {
        let held_floors = state
            .map(|state| {
                crate::disk_pressure::held_cleanup_floors(state).unwrap_or_else(|error| {
                    report
                        .summary
                        .skipped
                        .push(format!("disk pressure floors unavailable: {error}"));
                    report.keep_boundary(
                        state.join(crate::disk_pressure::FILE),
                        "pressure_floors_unavailable",
                    );
                    Default::default()
                })
            })
            .unwrap_or_default();
        let table = fs::read("/proc/self/mountinfo").unwrap_or_default();
        let mounts = proc_mounts::mount_filesystems(&table).unwrap_or_default();
        let shm = self.shm.and_then(|root| root.canonicalize().ok());
        owned_devices.extend(
            found
                .iter()
                .filter(|item| crate::private_targets::owned(&item.path).unwrap_or(false))
                .map(|item| item.identity.0),
        );
        owned_devices.extend(writer_roots.iter().filter_map(|root| {
            root.symlink_metadata()
                .ok()
                .filter(|meta| meta.is_dir())
                .map(|meta| meta.dev())
        }));
        for path in builds
            .iter()
            .map(|row| row.mount.as_path())
            .chain(writer_roots.iter().map(PathBuf::as_path))
            .chain(self.roots.iter().map(PathBuf::as_path))
            .chain([self.repo])
            .chain(self.scratch.iter().map(PathBuf::as_path))
            .chain(self.shared.iter().map(PathBuf::as_path))
            .chain(self.shm)
            .chain(found.iter().map(|item| item.boundary.as_path()))
        {
            let Ok(root) = path.canonicalize() else {
                continue;
            };
            let Ok(measured_device) = root.metadata().map(|meta| meta.dev()) else {
                continue;
            };
            let id = builds
                .iter()
                .find(|row| row.mount == path)
                .map_or(measured_device, |row| row.device);
            if report.devices.contains_key(&id) {
                continue;
            }
            let mount = proc_mounts::mount_at(&mounts, &root);
            let pseudo = mount.is_some_and(|row| {
                matches!(
                    row.kind,
                    Some(
                        b"tmpfs"
                            | b"devtmpfs"
                            | b"ramfs"
                            | b"proc"
                            | b"sysfs"
                            | b"devpts"
                            | b"cgroup"
                            | b"cgroup2"
                    )
                )
            });
            if pseudo && !owned_devices.contains(&measured_device) {
                continue;
            }
            let space = match sample(&root).and_then(DiskSpace::validate) {
                Ok(space) => space,
                _ => {
                    report.keep_boundary(root, "drive_size_unavailable");
                    continue;
                }
            };
            if !root
                .metadata()
                .is_ok_and(|meta| meta.dev() == measured_device)
            {
                report.keep_boundary(root, "root_unavailable");
                continue;
            }
            let limits = if shm.as_ref().is_some_and(|shm| root.starts_with(shm)) {
                Thresholds {
                    alarm_free_bytes: 0,
                    cleanup_free_bytes: 0,
                }
                .into()
            } else {
                thresholds
            };
            let mut limits = limits.for_filesystem(space.total);
            if let Some(resume) = held_floors.get(&id) {
                limits = limits.held_until(*resume, space.total);
            }
            let mut device = Device::new(id, root, Some(space.free), limits);
            if let Some(row) = mount {
                device.mount = row.mount.point.clone();
            }
            report.devices.insert(id, device);
        }
    }
}

impl Candidate {
    /// Whether this writer candidate requires the tagged, Git-ignored Cargo proof.
    pub(crate) fn hand_writer_cargo(&self) -> bool {
        self.hand_writer
            && !self
                .hand_writer_original
                .as_deref()
                .unwrap_or(&self.path)
                .ends_with("node_modules")
    }

    /// Apply the hygiene age floor while preserving a stricter provider cutoff.
    pub fn enforce_age_floor(&mut self, cutoff: std::time::SystemTime) {
        if !self.hand_writer {
            self.cutoff = self.cutoff.min(cutoff);
        }
    }
}
