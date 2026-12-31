//! What a pass ended with: whether it was partial, what it did not reach and its pressure alerts.
#[cfg(target_os = "linux")]
use super::display_path;
use super::{HygieneReport, KeptPath};
#[cfg(target_os = "linux")]
use crate::{
    disk_hygiene_drive::owning_mount,
    host_link::{
        DISK_HYGIENE_BELOW_ALARM, DISK_HYGIENE_OUTER_PROBE_FAILED, DISK_HYGIENE_ZERO_PROGRESS,
    },
};
use serde_json::{json, Value};
use std::path::PathBuf;

/// The most unreached paths a report row lists by name.
const NAMED: usize = 50;

impl HygieneReport {
    /// Whether the pass left work for the next one because a time or listing limit ended it.
    pub fn partial(&self) -> bool {
        self.budget_exhausted || self.kept.iter().any(unreached)
    }

    /// Add the partial result to a report row: the unreached paths, the largest known first.
    pub(super) fn add_partial(&self, row: &mut Value) {
        let mut rows: Vec<_> = self.kept.iter().filter(|row| unreached(row)).collect();
        rows.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
        row["partial"] = self.partial().into();
        row["not_reached_count"] = rows.len().into();
        rows.truncate(NAMED);
        row["not_reached"] = json!(rows);
    }

    /// Keep `path` for `reason`; only Linux names the filesystem it lies on.
    pub fn keep_boundary(&mut self, path: PathBuf, reason: &'static str) {
        self.summary.alarm |= matches!(reason, "root_unavailable" | "drive_size_unavailable");
        #[cfg(target_os = "linux")]
        let device = path
            .metadata()
            .ok()
            .map(|meta| super::file_identity(&meta).0);
        #[cfg(not(target_os = "linux"))]
        let device = None;
        self.kept.push(KeptPath {
            device,
            path,
            bytes: None,
            bytes_is_lower_bound: false,
            reason,
        });
    }

    /// Keep what a stage named as not reached; a path the pass already keeps stays one row.
    pub fn keep_timed_out(&mut self) {
        for (path, bytes) in std::mem::take(&mut self.summary.timed_out) {
            self.budget_exhausted = true;
            if self.kept.iter().any(|row| row.path == path) {
                continue;
            }
            self.keep_boundary(path, "run_budget");
            self.kept.last_mut().expect("kept above").bytes = bytes;
        }
    }

    /// Detect pressure and route kept paths by the same configured boundaries as reclamation.
    #[cfg(target_os = "linux")]
    pub(crate) fn pressure_events(&mut self) -> Vec<Value> {
        let partial = self.partial();
        let mut alerts: Vec<_> = self
            .outer_drive_probe_failures
            .iter()
            .map(|failure| {
                let mut event = json!(failure);
                event["rule"] = DISK_HYGIENE_OUTER_PROBE_FAILED.into();
                event["outer_drive"] = true.into();
                event
            })
            .collect();
        for (row, outer) in self
            .devices
            .values()
            .map(|row| (row, false))
            .chain(self.outer_drives.iter().map(|row| (row, true)))
        {
            let Some(free) = row.end_free_bytes else {
                continue;
            };
            let below_cleanup = free < row.cleanup_floor_bytes;
            let below_alarm = free < row.alarm_floor_bytes;
            self.summary.alarm |= below_alarm;
            let rule = if outer {
                below_alarm.then_some((DISK_HYGIENE_BELOW_ALARM, row.alarm_floor_bytes))
            } else {
                match (below_cleanup, below_alarm, row.freed_bytes) {
                    (true, _, 0) => Some((DISK_HYGIENE_ZERO_PROGRESS, row.cleanup_floor_bytes)),
                    (_, true, 1..) => Some((DISK_HYGIENE_BELOW_ALARM, row.alarm_floor_bytes)),
                    _ => None,
                }
            };
            let mut kept: Vec<_> = self
                .kept
                .iter()
                .filter(|path| {
                    path.device == Some(row.device)
                        && (!outer
                            || owning_mount(
                                &path.path,
                                self.outer_drive_mounts.iter().map(PathBuf::as_path),
                            ) == Some(row.mount.as_path()))
                })
                .collect();
            if kept.is_empty() && (below_cleanup || rule.is_some()) {
                self.kept.push(KeptPath {
                    device: Some(row.device),
                    path: row.root.clone(),
                    bytes: None,
                    bytes_is_lower_bound: false,
                    reason: "no_candidates",
                });
                kept = self.kept.last().into_iter().collect();
            }
            if let Some((rule, floor)) = rule {
                self.summary.alarm = true;
                if rule == DISK_HYGIENE_ZERO_PROGRESS && !self.summary.dry_run && !partial {
                    self.summary.error.get_or_insert_with(|| {
                        self.process_reader.clone().unwrap_or_else(|| {
                            format!("disk hygiene zero progress on {}", display_path(&row.mount))
                        })
                    });
                }
                kept.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
                kept.truncate(5);
                let mut event = json!({"rule": rule, "device": row.device, "mount": display_path(&row.mount), "end_free_bytes": free,
                    "floor_bytes": floor, "freed_bytes": row.freed_bytes, "observed_at": row.observed_at, "kept": kept, "process_reader": self.process_reader});
                if outer {
                    event["outer_drive"] = true.into();
                }
                alerts.push(event);
            }
        }
        alerts
    }
}

/// Whether a kept path was left because the pass ran out of time or listing room.
fn unreached(row: &KeptPath) -> bool {
    matches!(row.reason, "run_budget" | "discovery_budget")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// An observed outer-drive sample per configured mount, even on one device.
    #[cfg(target_os = "linux")]
    fn outer_drive(mount: &str, start: u64, end: u64) -> super::super::Device {
        let mut row = super::super::Device::new(
            1,
            mount.into(),
            Some(start),
            super::super::Thresholds {
                alarm_free_bytes: 10,
                cleanup_free_bytes: 20,
            },
        );
        row.end_free_bytes = Some(end);
        row.observed_at = Some(123);
        row
    }

    /// Only final readings still below the alarm floor produce an outer-volume alert.
    #[test]
    #[cfg(target_os = "linux")]
    fn review_outer_drive_alert_uses_final_sample() {
        let mut report = HygieneReport::new(Duration::ZERO, false);
        report.outer_drives = vec![
            outer_drive("/recovering", 3, 9),
            outer_drive("/recovered", 4, 20),
        ];
        let alerts = report.pressure_events();
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert_eq!(alerts[0]["mount"], "/recovering");
        assert_eq!(alerts[0]["end_free_bytes"], 9);
        assert_eq!(alerts[0]["observed_at"], 123);
    }

    /// Kept paths and the no-candidate entry belong to their own configured mounts.
    #[test]
    #[cfg(target_os = "linux")]
    fn review_nested_outer_drive_alerts_own_their_kept_paths() {
        let mut report = HygieneReport::new(Duration::ZERO, false);
        report.outer_drives = vec![
            outer_drive("/parent", 3, 3),
            outer_drive("/parent/child", 4, 4),
        ];
        report.outer_drive_mounts = vec!["/parent".into(), "/parent/child".into()];
        let mut child = kept("/parent/child/cargo-target", Some(100), "active");
        child.device = Some(1);
        report.kept.push(child);
        for _ in 0..2 {
            let alerts = report.pressure_events();
            assert_eq!(alerts.len(), 2, "{alerts:?}");
            assert_eq!(alerts[0]["kept"].as_array().unwrap().len(), 1);
            assert_eq!(alerts[0]["kept"][0]["path"], "/parent");
            assert_eq!(alerts[0]["kept"][0]["reason"], "no_candidates");
            assert_eq!(alerts[1]["kept"].as_array().unwrap().len(), 1);
            assert_eq!(alerts[1]["kept"][0]["path"], "/parent/child/cargo-target");
        }
        assert_eq!(report.kept.len(), 2);
        report.outer_drives.pop();
        let alerts = report.pressure_events();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0]["kept"].as_array().unwrap().len(), 1);
        assert_eq!(alerts[0]["kept"][0]["path"], "/parent");
    }

    /// Two low configured mounts sharing a device each keep a separate outbox receipt.
    #[test]
    #[cfg(target_os = "linux")]
    fn review_outer_drive_alerts_persist_for_each_mount() {
        let state = tempfile::tempdir().unwrap();
        let mut report = HygieneReport::new(Duration::from_secs(123), true);
        report.outer_drives = vec![outer_drive("/first", 3, 3), outer_drive("/second", 4, 4)];
        report.outer_drive_mounts = vec!["/first".into(), "/second".into()];
        let persist = || Ok("fixture".to_owned());
        for _ in 0..2 {
            let (written, queued) = report.persist(state.path(), persist);
            written.unwrap();
            queued.unwrap();
        }
        let mut mounts: Vec<_> = std::fs::read_dir(state.path().join("watchdog/outbox"))
            .unwrap()
            .map(|file| {
                let bytes = std::fs::read(file.unwrap().path()).unwrap();
                let event: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(event["kept"][0]["path"], event["mount"]);
                event["mount"].as_str().unwrap().to_owned()
            })
            .collect();
        mounts.sort();
        assert_eq!(mounts, ["/first", "/second"]);
    }

    /// A kept row as a stage leaves it.
    fn kept(path: &str, bytes: Option<u64>, reason: &'static str) -> KeptPath {
        KeptPath {
            device: None,
            path: path.into(),
            bytes,
            bytes_is_lower_bound: false,
            reason,
        }
    }

    #[test]
    fn not_reached_counts_the_unreached_paths_and_names_the_largest_first() {
        let mut report = HygieneReport::new(Duration::ZERO, false);
        let small = |n| kept(&format!("/small/{n:02}"), Some(1), "run_budget");
        report.kept = (0..50).rev().map(small).collect();
        report.kept.push(kept("/unsized", None, "discovery_budget"));
        report
            .kept
            .push(kept("/large", Some(9), "discovery_budget"));
        report.kept.push(kept("/young", Some(100), "young"));
        let row = report.report_json().unwrap();
        assert_eq!(row["not_reached_count"], 52);
        let named = row["not_reached"].as_array().unwrap();
        let named: Vec<_> = named.iter().map(|row| &row["path"]).collect();
        assert_eq!(named.len(), NAMED);
        assert_eq!(named[..3], ["/large", "/small/00", "/small/01"]);
        assert_eq!(named[NAMED - 1], "/small/48");
    }

    #[test]
    fn a_path_a_stage_did_not_reach_is_named_once_with_its_size() {
        let mut report = HygieneReport::new(Duration::ZERO, false);
        report.kept.push(kept("/known", None, "run_budget"));
        report.summary.timed_out = vec![("/known".into(), None), ("/clone".into(), Some(7))];
        report.keep_timed_out();
        let row = report.report_json().unwrap();
        assert!(report.budget_exhausted);
        assert_eq!(row["not_reached_count"], 2);
        assert_eq!(row["not_reached"][0]["path"], "/clone");
        assert_eq!(row["not_reached"][0]["bytes"], 7);
    }

    /// A clone count cut short by its time says nothing about reclamation: a drive below its
    /// cleanup floor that freed nothing is still a failed pass.
    #[test]
    #[cfg(target_os = "linux")]
    fn an_unfinished_clone_count_does_not_hide_zero_progress() {
        let mut report = HygieneReport::new(Duration::ZERO, false);
        report
            .devices
            .insert(1, outer_drive("/work", 3, 3));
        report.keep_boundary("/work/hand/clone/rust/target".into(), "count_budget");
        assert!(!report.partial());
        let alerts = report.pressure_events();
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert!(report.summary.error.is_some(), "{report:?}");
    }
}
