//! Conservative cleanup of registered worktrees under an explicit root.
#[path = "disk_fast_worktrees.rs"]
mod fast_worktrees;
#[cfg(target_os = "linux")]
#[path = "reaper/finished_targets.rs"]
mod finished_targets;
#[cfg(target_os = "linux")]
#[path = "disk_hygiene_plan.rs"]
mod plan;
#[cfg(target_os = "linux")]
pub use crate::disk_finished_runs::{
    sweep_finished_runs, sweep_finished_runs_in, sweep_finished_runs_with_units,
};
#[cfg(target_os = "linux")]
pub use crate::sweep_runs::RunIndex;
#[cfg(target_os = "linux")]
pub use finished_targets::reap_finished_targets;
#[cfg(target_os = "linux")]
pub(crate) use hygiene_report::display_path;
#[cfg(target_os = "linux")]
pub(crate) use hygiene_report::OuterDriveProbeFailure;
#[cfg(any(target_os = "linux", windows))]
pub use hygiene_report::{Device, HygieneReport, KeptPath};
#[cfg(target_os = "linux")]
pub use plan::{
    rank_candidates, reclaim, reclaim_in_order, reclaim_with_final_protection, refresh_ranking,
    Budget, Candidate, FinalProof, Layout, Ranked, ReclaimChecks, StatedThresholds,
};
#[cfg(any(target_os = "linux", windows))]
#[path = "disk_hygiene_outcome.rs"]
mod outcome;

use crate::host_command;
use serde::Serialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime},
};

#[derive(Default)]
pub struct Guards {
    pub pinned: Vec<PathBuf>,
    pub live: Vec<PathBuf>,
}
#[cfg(target_os = "linux")]
pub use inventory::HygieneInventory;

#[cfg(target_os = "linux")]
pub(crate) use crate::main_target::file_identity;

#[cfg(target_os = "linux")]
pub(crate) fn invalid_inventory() -> io::Error {
    io::Error::other("unusable hygiene process inventory")
}

#[cfg(target_os = "linux")]
#[path = "disk_hygiene_inventory.rs"]
mod inventory;

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub free_bytes: u64,
    pub alarm: bool,
    pub dry_run: bool,
    pub freed_bytes: u64,
    pub actions: Vec<String>,
    pub skipped: Vec<String>,
    pub error: Option<String>,
    /// Removals a dry run has named so far: a later pass over the same bytes counts them once.
    #[serde(skip)]
    pub projected: Projection,
    #[cfg(target_os = "linux")]
    #[serde(skip)]
    pub automatic: crate::automatic_reap::AutomaticDetails,
    /// Some operation ran out of its stage's time.
    #[serde(skip)]
    pub budget_exhausted: bool,
    /// Paths a stage did not reach in its time, with their size where one is known.
    #[serde(skip)]
    pub timed_out: Vec<(PathBuf, Option<u64>)>,
}

impl Report {
    /// Note a path an operation failed on: one that ran out of time is kept as `run_budget`.
    pub(crate) fn skip_failed(&mut self, path: &Path, context: &str, error: &io::Error) {
        let late = error.kind() == io::ErrorKind::TimedOut;
        self.budget_exhausted |= late;
        if late {
            self.timed_out.push((path.to_path_buf(), None));
        }
        let path = path.display();
        self.skipped.push(match late {
            true => format!("{path}: run_budget"),
            false => format!("{path}: {context}{error}"),
        });
    }
}

#[cfg(any(target_os = "linux", windows))]
mod hygiene_report {
    use super::*;
    use serde::Serializer;
    use std::collections::BTreeMap;
    #[cfg(target_os = "linux")]
    use std::{fmt::Write as _, os::unix::ffi::OsStrExt};

    #[derive(Debug, Serialize)]
    pub struct Device {
        pub device: u64,
        pub start_free_bytes: Option<u64>,
        pub end_free_bytes: Option<u64>,
        pub alarm_floor_bytes: u64,
        pub cleanup_floor_bytes: u64,
        pub freed_bytes: u64,
        pub projected_bytes: u64,
        #[serde(serialize_with = "serialize_path")]
        pub root: PathBuf,
        #[serde(serialize_with = "serialize_path")]
        pub mount: PathBuf,
        #[serde(skip)]
        pub(super) observed_at: Option<u64>,
    }

    impl Device {
        /// Start a ledger for one device and retain the boundary used to sample it.
        pub fn new(device: u64, root: PathBuf, available: Option<u64>, limits: Thresholds) -> Self {
            Self {
                device,
                start_free_bytes: available,
                end_free_bytes: None,
                alarm_floor_bytes: limits.alarm_free_bytes,
                cleanup_floor_bytes: limits.cleanup_free_bytes,
                freed_bytes: 0,
                projected_bytes: 0,
                mount: root.clone(),
                root,
                observed_at: None,
            }
        }

        /// Store the outcome of an actual sample, including an unavailable reading.
        pub(crate) fn observe(&mut self, free: Option<u64>, observed_at: u64) {
            self.end_free_bytes = free;
            self.observed_at = Some(observed_at);
        }

        /// Timestamp a successful reading at the point it is recorded.
        #[cfg(target_os = "linux")]
        pub(crate) fn observe_now(&mut self, free: u64) {
            let now = std::time::UNIX_EPOCH
                .elapsed()
                .unwrap_or_default()
                .as_secs();
            self.observe(Some(free), now);
        }

        /// Clear the current sample and return any timestamped free-space reading.
        #[cfg(target_os = "linux")]
        pub(crate) fn take_observation(&mut self) -> Option<(u64, u64)> {
            self.end_free_bytes.take().zip(self.observed_at.take())
        }

        /// Use the newest sample for apply and include earlier projections in a preview.
        #[cfg(target_os = "linux")]
        pub(super) fn reclaim_free_bytes(&self, apply: bool) -> Option<u64> {
            if apply {
                if self.observed_at.is_some() {
                    self.end_free_bytes
                } else {
                    self.start_free_bytes
                }
            } else {
                self.start_free_bytes
                    .map(|free| free.saturating_add(self.projected_bytes))
            }
        }
    }

    #[derive(Debug, Serialize)]
    pub struct KeptPath {
        pub device: Option<u64>,
        #[serde(serialize_with = "serialize_path")]
        pub path: PathBuf,
        pub bytes: Option<u64>,
        pub bytes_is_lower_bound: bool,
        pub reason: &'static str,
    }

    /// A failed final probe and any earlier reading retained for that mount.
    #[cfg(target_os = "linux")]
    #[derive(Debug, Serialize)]
    pub(crate) struct OuterDriveProbeFailure {
        #[serde(serialize_with = "serialize_path")]
        pub mount: PathBuf,
        pub device: Option<u64>,
        pub timed_out: bool,
        pub last_free_bytes: Option<u64>,
        pub observed_at: Option<u64>,
    }

    /// Preserve non-UTF-8 bytes in hygiene diagnostics on Linux.
    #[cfg(target_os = "linux")]
    pub(crate) fn display_path(path: &Path) -> String {
        let mut display = String::new();
        for chunk in path.as_os_str().as_bytes().utf8_chunks() {
            display.push_str(&chunk.valid().replace('%', "%25"));
            for byte in chunk.invalid() {
                write!(display, "%{byte:02X}").unwrap();
            }
        }
        display
    }

    fn serialize_path<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        #[cfg(target_os = "linux")]
        let path = display_path(path);
        #[cfg(windows)]
        let path = path.to_string_lossy();
        serializer.serialize_str(&path)
    }

    #[derive(Debug, Default)]
    pub struct HygieneReport {
        pub summary: Report,
        pub devices: BTreeMap<u64, Device>,
        /// Separate readings for the volumes that back opted-in profile drives.
        pub outer_drives: Vec<Device>,
        #[cfg(target_os = "linux")]
        pub(crate) outer_drive_probe_failures: Vec<OuterDriveProbeFailure>,
        /// Configured drive boundaries, including ones without a sample on this pass.
        #[cfg(target_os = "linux")]
        pub(crate) outer_drive_mounts: Vec<PathBuf>,
        pub kept: Vec<KeptPath>,
        pub started_at: Duration,
        pub time_to_first_removal: Option<f64>,
        pub first_removal_deadline_missed: bool,
        pub stage_durations: BTreeMap<&'static str, f64>,
        pub budget_exhausted: bool,
        /// The process reader fault of a run whose inventory fell back to a degraded scan.
        pub process_reader: Option<String>,
        pub missing_run_records: usize,
        pub unreadable_processes: BTreeMap<String, String>,
    }

    impl HygieneReport {
        /// Begin a hygiene report with an absolute timestamp and an empty device ledger.
        pub fn new(started_at: Duration, dry_run: bool) -> Self {
            Self {
                summary: Report {
                    dry_run,
                    ..Report::default()
                },
                started_at,
                ..Self::default()
            }
        }

        /// Render the standard hygiene receipt for the device samples available on this host.
        pub fn report_json(&self) -> io::Result<serde_json::Value> {
            use serde_json::json;
            let mut report = serde_json::to_value(&self.summary)?;
            let least_free = self
                .devices
                .values()
                .filter_map(|row| Some((row.end_free_bytes?, &row.mount)))
                .min();
            let mut extra = json!({
                "free_bytes": least_free.map(|(bytes, _)| bytes),
                "free_bytes_mount": least_free.map(|(_, mount)| {
                    #[cfg(target_os = "linux")]
                    let mount = display_path(mount);
                    #[cfg(windows)]
                    let mount = mount.to_string_lossy();
                    mount
                }),
                "would_free_bytes": self.summary.projected.bytes(),
                "missing_run_records": self.missing_run_records,
                "unreadable_process_count": self.unreadable_processes.len(),
                "unreadable_processes": self.unreadable_processes, "devices": self.devices.values().collect::<Vec<_>>(), "kept": self.kept,
                "started_at": self.started_at.as_secs(), "time_to_first_removal": self.time_to_first_removal,
                "first_removal_deadline_missed": self.first_removal_deadline_missed,
                "stage_durations": self.stage_durations, "budget_exhausted": self.budget_exhausted,
                "process_reader": self.process_reader
            });
            report
                .as_object_mut()
                .unwrap()
                .append(extra.as_object_mut().unwrap());
            if !self.outer_drives.is_empty() {
                report["outer_drives"] = json!(self.outer_drives);
            }
            #[cfg(target_os = "linux")]
            if !self.outer_drive_probe_failures.is_empty() {
                report["outer_drive_probe_failures"] = json!(self.outer_drive_probe_failures);
            }
            self.add_partial(&mut report);
            Ok(report)
        }

        /// Record a device's final sample. A failed sample contributes no available bytes.
        pub fn sample_end(&mut self, device: u64, free: io::Result<u64>, observed_at: u64) {
            let row = self.devices.get_mut(&device).expect("registered device");
            let free = free
                .inspect_err(|error| {
                    self.summary.alarm = true;
                    self.summary.error.get_or_insert_with(|| {
                        format!(
                            "mount {} (device {device}) final free space unavailable: {error}",
                            row.mount.display()
                        )
                    });
                })
                .ok();
            row.observe(free, observed_at);
        }
    }
}

/// Paths a dry run would remove, with the bytes credited for each. Nothing is removed, so a
/// second pass over the same tree must not count a subtree again.
#[derive(Debug, Default)]
pub struct Projection(Vec<(PathBuf, u64)>);

impl Projection {
    /// Sum the unique bytes in the dry-run ledger.
    pub fn bytes(&self) -> u64 {
        self.0
            .iter()
            .map(|(_, bytes)| *bytes)
            .fold(0, u64::saturating_add)
    }

    /// Combine projections from multiple passes without double-counting nested trees.
    pub fn extend(&mut self, other: Self) {
        for (path, bytes) in other.0 {
            self.project(&path, bytes);
        }
    }

    /// Return the proposed paths in decreasing size order with stable tie-breaking.
    #[cfg(target_os = "linux")]
    pub fn preview(&self) -> (Vec<serde_json::Value>, u64) {
        let mut rows: Vec<_> = self.0.iter().collect();
        rows.sort_by(|(pa, ba), (pb, bb)| bb.cmp(ba).then_with(|| pa.cmp(pb)));
        let rows = rows
            .into_iter()
            .map(|(path, bytes)| serde_json::json!({ "path": display_path(path), "bytes": bytes }))
            .collect();
        (rows, self.bytes())
    }
    /// Whether `path` is, or lies under, a path already projected for removal.
    pub fn covers(&self, path: &Path) -> bool {
        self.0.iter().any(|(done, _)| path.starts_with(done))
    }

    /// Bytes already credited for removals at or under `path`.
    pub fn under(&self, path: &Path) -> u64 {
        self.0
            .iter()
            .filter(|(done, _)| done.starts_with(path))
            .fold(0, |sum, (_, bytes)| sum.saturating_add(*bytes))
    }

    /// Records the removal of `path` (`bytes` including everything under it) and returns the
    /// bytes it adds to the credit: none when it is covered, and not those of projected
    /// descendants, which the ancestor now replaces.
    pub fn project(&mut self, path: &Path, bytes: u64) -> u64 {
        if self.covers(path) {
            return 0;
        }
        let inside = self.under(path);
        self.0.retain(|(done, _)| !done.starts_with(path));
        self.0.push((path.to_path_buf(), bytes));
        bytes.saturating_sub(inside)
    }
}
/// Absolute byte thresholds; the alarm matches the spawner floor in GiB.
#[derive(Clone, Copy)]
pub struct Thresholds {
    pub alarm_free_bytes: u64,
    pub cleanup_free_bytes: u64,
}
impl Default for Thresholds {
    fn default() -> Self {
        Self {
            alarm_free_bytes: 5 * 1024 * 1024 * 1024,
            cleanup_free_bytes: 10_000_000_000,
        }
    }
}
impl Thresholds {
    pub fn validate(self) -> io::Result<Self> {
        if self.alarm_free_bytes == 0 || self.cleanup_free_bytes < self.alarm_free_bytes {
            return Err(io::Error::other(
                "require 0 < alarm-free-bytes <= cleanup-free-bytes",
            ));
        }
        Ok(self)
    }

    /// The floors of a filesystem where none is stated: below 64 GB a built-in byte figure is
    /// at most a tenth of its size.
    pub fn built_in_for(total: u64) -> Self {
        let mut bytes = Self::default();
        if total < 64_000_000_000 {
            bytes.alarm_free_bytes = bytes.alarm_free_bytes.min(total / 10);
            bytes.cleanup_free_bytes = bytes.cleanup_free_bytes.min(total / 10);
        }
        bytes.for_filesystem(total)
    }

    /// Trigger at the absolute thresholds or when 75%/80% of the filesystem is used. An absolute
    /// threshold counts up to half of the filesystem, so a small one that is empty is no alarm.
    pub fn for_filesystem(self, total: u64) -> Self {
        let free_threshold = |percent| (u128::from(total) * percent / 100 + 1) as u64;
        Self {
            alarm_free_bytes: self.alarm_free_bytes.min(total / 2).max(free_threshold(25)),
            cleanup_free_bytes: self
                .cleanup_free_bytes
                .min(total / 2)
                .max(free_threshold(20)),
        }
    }

    /// Keep cleaning a held filesystem up to the mark at which admission starts builds again.
    /// A filesystem that can never reach the mark is cleaned to half of its size.
    pub fn held_until(mut self, resume: u64, total: u64) -> Self {
        let mark = if resume < total { resume } else { total / 2 };
        self.cleanup_free_bytes = self.cleanup_free_bytes.max(mark);
        self
    }
}
/// The limit of one Git read of the cleaner.
pub(crate) const GIT_LIMIT: Duration = Duration::from_secs(30);

/// Probe Git without refreshing the index or its timestamps.
pub fn git(repo: &Path, args: &[&str]) -> io::Result<String> {
    git_by(repo, args, None)
}

/// [`git`] in a cleanup stage: the read ends by `end`, and within the cleaner's limit.
pub(crate) fn git_by(repo: &Path, args: &[&str], end: Option<Instant>) -> io::Result<String> {
    let bytes = host_command::output_before(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["--no-optional-locks", "-c", "core.hooksPath=/dev/null"])
            .args(args),
        GIT_LIMIT,
        end,
    )?;
    String::from_utf8(bytes).map_err(io::Error::other)
}
impl Guards {
    /// A run directory has no receipt yet and is retained as a protection boundary.
    pub const MISSING_RUN_RECORD: &str = "run record missing";

    /// Pinned worktrees exported by md-sync plus authoritative active run and review checkouts.
    /// Unreadable or malformed protection records abort the check.
    pub fn load(pins: &Path, state: &Path) -> io::Result<Self> {
        Self::load_reporting(pins, state, |_, _| ())
    }

    /// Load protections, retaining directories without a receipt and reporting missing evidence.
    pub fn load_reporting(
        pins: &Path,
        state: &Path,
        mut skipped: impl FnMut(&std::ffi::OsStr, &'static str),
    ) -> io::Result<Self> {
        let mut guards = Self {
            pinned: serde_json::from_slice(&fs::read(pins)?).map_err(io::Error::other)?,
            live: vec![],
        };
        if guards.pinned.iter().any(|p| !p.is_absolute()) {
            return Err(io::Error::other("pins must be absolute paths"));
        }
        let entries = match fs::read_dir(state.join("runs")) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(guards),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                match fs::metadata(entry.path()) {
                    Ok(meta) if !meta.is_dir() => continue,
                    Ok(_) => (),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error),
                }
            } else if !kind.is_dir() {
                continue;
            }
            let path = entry.path().join("record.json");
            let read_record = || {
                if !path.metadata()?.is_file() {
                    return Err(io::Error::other("run record is not a regular file"));
                }
                fs::read(&path)
            };
            let bytes = match read_record() {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    guards.live.push(entry.path());
                    skipped(&entry.file_name(), Self::MISSING_RUN_RECORD);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let row: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(io::Error::other)?;
            if !crate::sweep_runs::finished(&row)? {
                if crate::run::review_signal::is_origin_copy(&row) {
                    skipped(&entry.file_name(), "remote run receipt");
                    continue;
                }
                let mut paths = crate::sweep_runs::paths(&row)?;
                if let Some(review) = row.get("review_checkout").filter(|value| !value.is_null()) {
                    let review = review
                        .as_str()
                        .map(Path::new)
                        .filter(|path| path.is_absolute())
                        .ok_or_else(|| io::Error::other("invalid review checkout in active run"))?;
                    paths.push(review.to_path_buf());
                }
                if paths.is_empty() {
                    // A starting native run may not have published its checkout yet.
                    guards.live.push(entry.path());
                    skipped(&entry.file_name(), "active run has no checkout");
                    continue;
                }
                guards.live.extend(paths);
            }
        }
        Ok(guards)
    }
    pub fn protected_name(path: &Path) -> bool {
        path.components().any(|c| {
            c.as_os_str() == "plangraph-md-sync"
                || c.as_os_str().to_string_lossy().starts_with("live-")
        })
    }
    /// An unfinished run owns `path`: a recorded checkout or attempt is the path or sits inside it.
    /// A run whose checkout is an ancestor (the repository root) owns nothing below it.
    pub fn live_run_owns(&self, path: &Path) -> bool {
        self.live.iter().any(|p| {
            let p = p.canonicalize().unwrap_or_else(|_| p.clone());
            p.starts_with(path)
        })
    }
    /// A reserved name, a pin on `path` or a pin nested in it protects it. Pins are not runs.
    pub fn pin_protects(&self, path: &Path) -> bool {
        Self::protected_name(path)
            || self.pinned.iter().any(|p| {
                let p = p.canonicalize().unwrap_or_else(|_| p.clone());
                path.starts_with(&p) || p.starts_with(path)
            })
    }
    /// Broad protection for deletion: `pin_protects` plus any run overlapping `path` in either
    /// direction, so classification and deletion share one pin rule.
    pub fn protects(&self, path: &Path) -> bool {
        self.pin_protects(path)
            || self.live.iter().any(|p| {
                let p = p.canonicalize().unwrap_or_else(|_| p.clone());
                path.starts_with(&p) || p.starts_with(path)
            })
    }
}
/// Minimum idle time for all scheduled Linux hygiene removals.
#[cfg(target_os = "linux")]
pub const HYGIENE_IDLE: Duration = Duration::from_secs(24 * 3600);

/// Check every descendant against the hygiene cutoff before removing an entire tree.
#[cfg(target_os = "linux")]
pub fn idle_tree(path: &Path, cutoff: SystemTime, end: std::time::Instant) -> io::Result<bool> {
    Ok(scan_hygiene_tree(path, end)?.1 <= cutoff)
}

/// Measure a scheduled removal tree with a deadline and nested project protection.
#[cfg(target_os = "linux")]
pub(crate) fn scan_hygiene_tree(
    path: &Path,
    end: std::time::Instant,
) -> io::Result<(u64, SystemTime)> {
    scan_with(
        path,
        &mut |_| std::time::Instant::now() < end,
        &mut |path| {
            if reserved_component(path) {
                Err(crate::cleanup_policy::protected())
            } else {
                Ok(())
            }
        },
        &|_| Ok(true),
    )
}

/// Protect built-in project names within a bounded walk as well as at its root.
#[cfg(target_os = "linux")]
pub(crate) fn reserved_component(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        crate::cleanup_policy::Policy::contains_reserved_project_name(&name.to_string_lossy())
    })
}

pub fn scan(path: &Path) -> io::Result<(u64, SystemTime)> {
    scan_until(path, &mut |_| true)
}
pub(crate) fn scan_until(
    path: &Path,
    visit: &mut impl FnMut(u64) -> bool,
) -> io::Result<(u64, SystemTime)> {
    scan_children_until(path, visit, |_| Ok(true))
}

/// Measure this tree with an optional filter on its immediate children.
pub(crate) fn scan_children_until(
    path: &Path,
    visit: &mut impl FnMut(u64) -> bool,
    include: impl Fn(&fs::DirEntry) -> io::Result<bool>,
) -> io::Result<(u64, SystemTime)> {
    scan_with(path, visit, &mut |_| Ok(()), &include)
}

/// Visit the paths accepted by the caller and apply its guard at every depth.
pub(crate) fn scan_with(
    path: &Path,
    visit: &mut impl FnMut(u64) -> bool,
    guard: &mut impl FnMut(&Path) -> io::Result<()>,
    include: &dyn Fn(&fs::DirEntry) -> io::Result<bool>,
) -> io::Result<(u64, SystemTime)> {
    if !visit(0) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    guard(path)?;
    let meta = fs::symlink_metadata(path)?;
    let mut newest = meta.modified()?;
    let mut bytes = if meta.is_file() { meta.len() } else { 0 };
    if !visit(bytes) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    if meta.is_dir() && !meta.file_type().is_symlink() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if !include(&entry)? {
                continue;
            }
            let (size, modified) = scan_with(&entry.path(), visit, guard, &|_| Ok(true))?;
            bytes = bytes.saturating_add(size);
            newest = newest.max(modified);
        }
    }
    Ok((bytes, newest))
}
fn available_or_skip<T>(result: io::Result<T>, tree: &Path, report: &mut Report) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            report.skipped.push(format!(
                "{}: filesystem unavailable: {error}",
                tree.display()
            ));
            None
        }
    }
}
// Stop at cache roots, and never walk directory symlinks.
fn collect_caches(root: &Path, path: &Path, caches: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let child = entry.path();
        let relative = child.strip_prefix(root).unwrap();
        let name = entry.file_name();
        if relative == Path::new("target")
            || relative == Path::new("node_modules")
            || relative == Path::new("rust/target")
            || name == "__pycache__"
            || name == ".pytest_cache"
        {
            caches.push(child);
        } else if name != ".git" && entry.file_type()?.is_dir() {
            collect_caches(root, &child, caches)?;
        }
    }
    Ok(())
}

fn disposable_caches(
    path: &Path,
    report: &mut Report,
    end: Option<Instant>,
) -> io::Result<Option<Vec<PathBuf>>> {
    let mut caches = Vec::new();
    collect_caches(path, path, &mut caches)?;
    if caches.iter().any(|p| {
        fs::symlink_metadata(p).map_or(true, |m| m.file_type().is_symlink() || !m.is_dir())
    }) {
        report
            .skipped
            .push(format!("{}: unsafe cache path", path.display()));
        return Ok(None);
    }
    let mut tracked_args = vec!["--literal-pathspecs", "ls-files", "--"];
    let relative: Vec<_> = caches
        .iter()
        .map(|p| {
            p.strip_prefix(path)
                .unwrap()
                .to_str()
                .ok_or_else(|| io::Error::other("non-UTF8 cache path"))
        })
        .collect::<io::Result<_>>()?;
    tracked_args.extend(relative.iter().copied());
    if !git_by(
        path,
        &["status", "--porcelain=v1", "--untracked-files=all"],
        end,
    )?
    .trim()
    .is_empty()
        || (!caches.is_empty() && !git_by(path, &tracked_args, end)?.trim().is_empty())
    {
        report
            .skipped
            .push(format!("{}: dirty or tracked cache", path.display()));
        return Ok(None);
    }
    // Enumerate only ignored non-cache data. --directory also emits untracked
    // ancestors of nested ignored caches (e.g. src/), so do not use it here.
    let exclusions: Vec<_> = relative
        .iter()
        .map(|cache| format!(":(top,literal,exclude){cache}"))
        .collect();
    let mut ignored_args = vec![
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "-z",
        "--",
        ".",
    ];
    ignored_args.extend(exclusions.iter().map(String::as_str));
    let ignored = git_by(path, &ignored_args, end)?;
    if !ignored.is_empty() {
        report
            .skipped
            .push(format!("{}: ignored non-cache files", path.display()));
        return Ok(None);
    }
    Ok(Some(caches))
}

/// Check ignored caches and journal each eligible removal.
#[allow(clippy::too_many_arguments)]
fn clean_caches(
    repo: &Path,
    path: &Path,
    guards: &Guards,
    now: SystemTime,
    apply: bool,
    state: Option<&Path>,
    report: &mut Report,
    end: Option<Instant>,
    unlink: &dyn Fn() -> bool,
    safe_to_remove: &impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<()> {
    let Some(caches) = disposable_caches(path, report, end)? else {
        return Ok(());
    };
    if caches.is_empty() {
        return Ok(());
    }
    let (_, newest) = scan(path)?;
    if now.duration_since(newest).unwrap_or_default() <= Duration::from_secs(24 * 3600) {
        return Ok(());
    }
    for cache in caches {
        if guards.protects(path)
            || !cache.canonicalize()?.starts_with(path)
            || !git_by(
                path,
                &["status", "--porcelain=v1", "--untracked-files=all"],
                end,
            )?
            .trim()
            .is_empty()
        {
            continue;
        }
        crate::cleanup_policy::Policy::load()?.check_until(&cache, Some(repo), end)?;
        let bytes = scan(&cache)?.0;
        if !safe_to_remove(path)? {
            report
                .skipped
                .push(format!("{}: active work or build", path.display()));
            break;
        }
        if apply {
            crate::cleanup_policy::remove_until(
                &cache,
                Some(repo),
                state,
                "idle-worktree-cache",
                end,
                || crate::cleanup_policy::last_step(end, unlink, || fs::remove_dir_all(&cache)),
            )?;
            report.freed_bytes = report.freed_bytes.saturating_add(bytes);
        } else {
            report.projected.project(&cache, bytes);
        }
        report.actions.push(format!(
            "{} {} bytes={bytes}",
            if apply { "removed" } else { "would-remove" },
            cache.display()
        ));
    }
    Ok(())
}

/// Reclaim unused caches under disk pressure and old disposable fast-check worktrees.
pub fn sweep(
    repo: &Path,
    root: &Path,
    guards: &Guards,
    now: SystemTime,
    free_bytes: u64,
    thresholds: Thresholds,
    apply: bool,
) -> io::Result<Report> {
    sweep_checked(
        repo,
        root,
        guards,
        now,
        free_bytes,
        thresholds,
        apply,
        |_| Ok(true),
    )
}

/// Recheck host protection after scanning and immediately before removing each cache.
#[allow(clippy::too_many_arguments)]
pub fn sweep_checked(
    repo: &Path,
    root: &Path,
    guards: &Guards,
    now: SystemTime,
    free_bytes: u64,
    thresholds: Thresholds,
    apply: bool,
    safe_to_remove: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<Report> {
    sweep_checked_in(
        repo,
        root,
        guards,
        now,
        free_bytes,
        thresholds,
        apply,
        None,
        None,
        &|| true,
        safe_to_remove,
    )
}

/// Reclaim worktree contents using the invocation's cleanup journal. Identity reads end by
/// `end`; `unlink` notes each removal at its last step and may refuse it.
#[allow(clippy::too_many_arguments)]
pub fn sweep_checked_in(
    repo: &Path,
    root: &Path,
    guards: &Guards,
    now: SystemTime,
    free_bytes: u64,
    thresholds: Thresholds,
    apply: bool,
    state: Option<&Path>,
    end: Option<Instant>,
    unlink: &dyn Fn() -> bool,
    safe_to_remove: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<Report> {
    let root = root.canonicalize()?;
    let mut report = Report {
        free_bytes,
        alarm: free_bytes < thresholds.alarm_free_bytes,
        dry_run: !apply,
        freed_bytes: 0,
        actions: vec![],
        skipped: vec![],
        error: None,
        ..Default::default()
    };
    let policy = crate::cleanup_policy::Policy::load()?;
    let protected_repo = match policy.protects_repo_until(repo, end) {
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            report.skip_failed(repo, "", &error);
            return Ok(report);
        }
        protected => protected?,
    };
    let listing = match git_by(repo, &["worktree", "list", "--porcelain", "-z"], end) {
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            report.skip_failed(repo, "", &error);
            return Ok(report);
        }
        listing => listing?,
    };
    for (index, block) in listing.split("\0\0").filter(|s| !s.is_empty()).enumerate() {
        let fields: Vec<_> = block.split('\0').collect();
        let Some(original) = fields.iter().find_map(|s| s.strip_prefix("worktree ")) else {
            continue;
        };
        let original = Path::new(original);
        let fast = fields.contains(&"detached")
            && original
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with("-fast"));
        if !fast && free_bytes >= thresholds.cleanup_free_bytes {
            continue;
        }
        let Some(path) = available_or_skip(original.canonicalize(), original, &mut report) else {
            continue;
        };
        let Some(metadata) = available_or_skip(fs::symlink_metadata(original), &path, &mut report)
        else {
            continue;
        };
        if index == 0
            || path == root
            || !path.starts_with(&root)
            || guards.protects(&path)
            || fields.iter().any(|s| s.starts_with("locked"))
            || metadata.file_type().is_symlink()
        {
            report
                .skipped
                .push(format!("{}: protected", path.display()));
            continue;
        }
        if protected_repo || policy.protects_path(&path) {
            report
                .skipped
                .push(format!("{}: protected project", path.display()));
            continue;
        }
        let result = if fast {
            fast_worktrees::remove_old_fast_tree(
                repo,
                &path,
                now,
                apply,
                state,
                &mut report,
                end,
                unlink,
                &safe_to_remove,
            )
        } else {
            clean_caches(
                repo,
                &path,
                guards,
                now,
                apply,
                state,
                &mut report,
                end,
                unlink,
                &safe_to_remove,
            )
        };
        if let Err(error) = result {
            report.skip_failed(&path, "probe/cleanup unavailable: ", &error);
        }
    }
    Ok(report)
}
