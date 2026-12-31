//! A host's live CPU, memory and work-drive readings, and the refusals the chooser's limits give them.
//! The measurements are supplied by callers; this module owns what each one means for placement.
use super::Policy;
use crate::{disk_runtime::DiskSpace, host_probe::HostProbe};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};

/// One configured work drive as measured now: its free bytes are the smaller of the guest
/// filesystem and any backing volume the sampler checked.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct DriveProbe {
    pub mount: String,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    /// Why this drive could not be measured or is not usable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The host probe with the work drives of the same moment. A release that predates the
/// drive list sends none, which reads as unmeasured and never as room.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LiveProbe {
    #[serde(flatten)]
    pub probe: HostProbe,
    #[serde(default)]
    pub work_drives: Vec<DriveProbe>,
    /// The disk-pressure guard's refusal while it holds builds on this host: no room, however idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_guard: Option<String>,
}

/// Read this host's drives and build guard beside the capacity `probe` taken now.
pub fn read_local(probe: HostProbe) -> LiveProbe {
    LiveProbe {
        probe,
        work_drives: read_drives(&crate::work_disks::configured_mounts(), |mount| {
            crate::work_disks::mounted_space(mount)
        }),
        build_guard: crate::disk_pressure::admit()
            .err()
            .map(|error| error.to_string()),
    }
}

/// Measure every configured work drive with `sample`, in the order the host lists them.
pub fn read_drives(
    mounts: &[PathBuf],
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> Vec<DriveProbe> {
    mounts
        .iter()
        .map(|mount| {
            let name = mount.to_string_lossy().into_owned();
            match sample(mount).and_then(DiskSpace::validate) {
                Ok(space) => DriveProbe {
                    mount: name,
                    free_bytes: Some(space.free),
                    total_bytes: Some(space.total),
                    error: None,
                },
                Err(error) => DriveProbe {
                    mount: name,
                    free_bytes: None,
                    total_bytes: None,
                    error: Some(error.to_string()),
                },
            }
        })
        .collect()
}

impl LiveProbe {
    /// The most free bytes on any measured work drive, or `None` where none was measured.
    pub fn best_drive_free(&self) -> Option<u64> {
        self.work_drives.iter().filter_map(|d| d.free_bytes).max()
    }

    /// The reason this host takes no new run now, judged by the chooser's own limits:
    /// CPU load per core and pressure, and the work-floor of free bytes on the best drive.
    /// `None` means no measured shortage; a missing measurement is not a shortage.
    pub fn refusal(&self, policy: &Policy) -> Option<String> {
        let probe = &self.probe;
        if let Some(guard) = &self.build_guard {
            return Some(format!("disk_guard: {guard}"));
        }
        if let (Some(load), cpus) = (probe.load1, probe.cpus.max(1)) {
            let per_core = load / cpus as f64;
            if per_core > policy.strict_load {
                return Some(format!(
                    "cpu_busy: load {load:.2} on {cpus} cores exceeds {:.2} per core",
                    policy.strict_load
                ));
            }
        }
        if let Some(psi) = probe.psi_cpu_avg10.filter(|psi| *psi > policy.max_psi_cpu) {
            return Some(format!(
                "cpu_busy: cpu pressure {psi:.1} exceeds {:.1}",
                policy.max_psi_cpu
            ));
        }
        if self.work_drives.is_empty() {
            return None;
        }
        match self.best_drive_free() {
            Some(free) if free >= policy.work_floor_bytes => None,
            Some(free) => Some(format!(
                "disk_low: best work drive has {} MB free, floor {} MB",
                free >> 20,
                policy.work_floor_bytes >> 20
            )),
            None => Some(format!(
                "disk_low: no work drive measured: {}",
                self.work_drives
                    .iter()
                    .filter_map(|d| d.error.as_deref())
                    .next()
                    .unwrap_or("unreadable")
            )),
        }
    }
}

/// One candidate host as the live chooser sees it: its reading, if any, and why it is closed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ranked {
    pub host: String,
    /// `None` when the host is open to a new run.
    pub refusal: Option<String>,
    pub load_per_core: Option<f64>,
    pub best_drive_free_bytes: Option<u64>,
    pub mem_available_mb: Option<u64>,
}

/// Order candidates by live room: open hosts first, the least loaded core first, then the most
/// free work-drive bytes. A host that could not be read is closed with that reason, never open.
pub fn rank(readings: Vec<(String, Result<LiveProbe, String>)>, policy: &Policy) -> Vec<Ranked> {
    let mut rows: Vec<Ranked> = readings
        .into_iter()
        .map(|(host, reading)| match reading {
            Ok(live) => Ranked {
                refusal: live.refusal(policy),
                load_per_core: live.probe.load1.map(|l| l / live.probe.cpus.max(1) as f64),
                best_drive_free_bytes: live.best_drive_free(),
                mem_available_mb: Some(live.probe.mem_available_mb),
                host,
            },
            Err(error) => Ranked {
                refusal: Some(format!("unreachable: {error}")),
                load_per_core: None,
                best_drive_free_bytes: None,
                mem_available_mb: None,
                host,
            },
        })
        .collect();
    rows.sort_by(|a, b| {
        let load = |r: &Ranked| r.load_per_core.unwrap_or(f64::MAX);
        (
            a.refusal.is_some(),
            load(a),
            std::cmp::Reverse(a.best_drive_free_bytes),
        )
            .partial_cmp(&(
                b.refusal.is_some(),
                load(b),
                std::cmp::Reverse(b.best_drive_free_bytes),
            ))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(load1: Option<f64>, cpus: usize) -> HostProbe {
        HostProbe {
            host_id: "fern".into(),
            os: "linux".into(),
            mem_total_mb: 16_000,
            mem_available_mb: 8_000,
            swap_total_mb: 0,
            swap_free_mb: 0,
            cpus,
            load1,
            load5: None,
            load15: None,
            psi_mem_avg10: None,
            psi_cpu_avg10: None,
            swap_in_pages: None,
            ts_ms: 1,
        }
    }

    fn live(load1: Option<f64>, drives: Vec<DriveProbe>) -> LiveProbe {
        LiveProbe {
            probe: probe(load1, 4),
            work_drives: drives,
            build_guard: None,
        }
    }

    fn drive(mount: &str, free_gb: Option<u64>) -> DriveProbe {
        DriveProbe {
            mount: mount.into(),
            free_bytes: free_gb.map(|gb| gb << 30),
            total_bytes: free_gb.map(|_| 1 << 40),
            error: free_gb.is_none().then(|| "work mount unavailable".into()),
        }
    }

    #[test]
    fn busy_cpu_and_full_drives_are_refused_with_their_reason() {
        let policy = Policy::default();
        let floor_gb = policy.work_floor_bytes >> 30;
        assert_eq!(
            live(Some(1.0), vec![drive("/a", Some(floor_gb + 50))]).refusal(&policy),
            None
        );
        let busy = live(Some(8.0), vec![drive("/a", Some(floor_gb + 50))]);
        assert!(busy
            .refusal(&policy)
            .unwrap()
            .starts_with("cpu_busy: load 8.00 on 4 cores"));
        let full = live(Some(1.0), vec![drive("/a", Some(1)), drive("/b", Some(2))]);
        assert!(full
            .refusal(&policy)
            .unwrap()
            .starts_with("disk_low: best work drive has 2048 MB"));
        let lost = live(Some(1.0), vec![drive("/a", None)]);
        assert!(lost
            .refusal(&policy)
            .unwrap()
            .ends_with("work mount unavailable"));
    }

    #[test]
    fn the_best_drive_decides_and_missing_readings_are_not_room_or_refusal() {
        let policy = Policy::default();
        let floor_gb = policy.work_floor_bytes >> 30;
        let two = live(
            Some(0.1),
            vec![drive("/a", Some(1)), drive("/b", Some(floor_gb + 1))],
        );
        assert_eq!(two.best_drive_free(), Some((floor_gb + 1) << 30));
        assert_eq!(two.refusal(&policy), None);
        let none = live(None, Vec::new());
        assert_eq!(none.best_drive_free(), None);
        assert_eq!(none.refusal(&policy), None);
    }

    #[test]
    fn a_held_build_guard_refuses_an_idle_host_with_room() {
        let policy = Policy::default();
        let mut idle = live(
            Some(0.0),
            vec![drive("/a", Some((policy.work_floor_bytes >> 30) + 50))],
        );
        assert_eq!(idle.refusal(&policy), None);
        idle.build_guard = Some("hostdrive floor 20 GB".into());
        assert_eq!(
            idle.refusal(&policy).unwrap(),
            "disk_guard: hostdrive floor 20 GB"
        );
    }

    #[test]
    fn ranking_puts_open_hosts_first_by_load_then_room_and_closes_unreadable_ones() {
        let policy = Policy::default();
        let gb = (policy.work_floor_bytes >> 30) + 50;
        let readings = vec![
            (
                "busy".to_owned(),
                Ok(live(Some(8.0), vec![drive("/a", Some(gb))])),
            ),
            ("gone".to_owned(), Err("ssh timed out".to_owned())),
            (
                "calm".to_owned(),
                Ok(live(Some(0.4), vec![drive("/a", Some(gb))])),
            ),
            (
                "calmer".to_owned(),
                Ok(live(Some(0.4), vec![drive("/a", Some(gb + 30))])),
            ),
            (
                "full".to_owned(),
                Ok(live(Some(0.0), vec![drive("/a", Some(1))])),
            ),
        ];
        let rows = rank(readings, &policy);
        let names: Vec<_> = rows
            .iter()
            .map(|r| (r.host.as_str(), r.refusal.is_some()))
            .collect();
        assert_eq!(names[..2], [("calmer", false), ("calm", false)]);
        assert!(names[2..].iter().all(|(_, closed)| *closed));
        let gone = rows.iter().find(|r| r.host == "gone").unwrap();
        assert_eq!(gone.refusal.as_deref(), Some("unreachable: ssh timed out"));
    }

    #[test]
    fn a_probe_from_an_older_release_parses_without_drives() {
        let old = serde_json::to_string(&probe(Some(0.5), 2)).unwrap();
        let parsed: LiveProbe = serde_json::from_str(&old).unwrap();
        assert!(parsed.work_drives.is_empty());
        let round: LiveProbe = serde_json::from_str(
            &serde_json::to_string(&live(Some(0.5), vec![drive("/a", Some(3))])).unwrap(),
        )
        .unwrap();
        assert_eq!(round.work_drives, vec![drive("/a", Some(3))]);
    }

    #[test]
    fn every_configured_drive_is_read_with_its_own_error() {
        let mounts = [
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c"),
        ];
        let drives = read_drives(&mounts, |mount| match mount.to_str() {
            Some("/a") => Ok(DiskSpace {
                free: 10,
                total: 100,
            }),
            Some("/b") => Ok(DiskSpace {
                free: 5,
                total: 100,
            }),
            _ => Err(io::Error::other("work mount unavailable")),
        });
        assert_eq!(drives.len(), 3);
        assert_eq!(drives[0].free_bytes, Some(10));
        assert_eq!(drives[1].free_bytes, Some(5));
        assert_eq!(drives[2].error.as_deref(), Some("work mount unavailable"));
    }
}
