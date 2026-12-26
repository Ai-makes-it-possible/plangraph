//! Sample configured build, worktree and scratch directories at each disk crossing above 85% used.
use crate::disk_hygiene::{display_path, HygieneReport, KeptPath};
use crate::host_link::enqueue_disk_hygiene;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[path = "disk_watermark_allocations.rs"]
mod allocations;
use allocations::Allocations;
pub use allocations::CargoTargets;

/// The alert names this many of the largest roots (rule 9.23).
const TOP_CONSUMERS: usize = 5;

#[derive(Debug, Deserialize, Serialize)]
struct Directory {
    path: PathBuf,
    bytes: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct Alert {
    free: u64,
    total: u64,
    directories: Vec<Directory>,
    /// When the directories were measured. A row written before this field existed has none: its
    /// freshness is unknown, and the next successful hot measurement replaces it.
    #[serde(default)]
    measured_at: Option<u64>,
}

/// One pass over the filesystems of `roots` at time `now`. A filesystem above 85% used is measured
/// again on every pass, so its row never outlives the latest hot sample; one at or below 85% is
/// forgotten. Returns the devices that crossed on this pass.
fn observe(
    active: &mut BTreeMap<u64, Alert>,
    roots: &BTreeMap<PathBuf, u64>,
    now: u64,
    sample: impl Fn(&Path) -> io::Result<(u64, u64)>,
    measure: impl Fn(&Path, u64) -> Option<u64>,
) -> Vec<u64> {
    let mut devices = BTreeMap::<_, Vec<_>>::new();
    for (path, device) in roots {
        devices.entry(*device).or_default().push(path);
    }
    let mut crossed = vec![];
    for (device, paths) in devices {
        let Some((free, total)) = paths.iter().find_map(|p| sample(p).ok()) else {
            continue;
        };
        if total == 0 {
            continue;
        }
        // Used strictly above 85% crosses; exactly 85% is recovery, as in the watchdog.
        if crate::work_disks::below_high_water(crate::disk_runtime::DiskSpace { free, total }) {
            active.remove(&device);
            continue;
        }
        let directories: Option<Vec<_>> = paths
            .into_iter()
            .map(|path| {
                measure(path, device).map(|bytes| Directory {
                    path: path.clone(),
                    bytes,
                })
            })
            .collect();
        let alert = active.entry(device).or_insert_with(|| {
            crossed.push(device);
            Alert {
                free,
                total,
                directories: Vec::new(),
                measured_at: None,
            }
        });
        alert.free = free;
        alert.total = total;
        if let Some(mut directories) = directories {
            directories.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
            directories.truncate(TOP_CONSUMERS);
            alert.directories = directories;
            alert.measured_at = Some(now);
        }
    }
    crossed
}

fn allocated(
    path: &Path,
    device: u64,
    roots: &BTreeMap<PathBuf, u64>,
    room: &impl Fn() -> bool,
) -> io::Result<u64> {
    let mut seen = HashSet::new();
    let mut bytes = 0u64;
    crate::cargo_size::walk(path, &|| room(), false, &mut |candidate, meta| {
        if meta.dev() != device
            || (candidate != path && roots.contains_key(candidate))
            || ((meta.is_dir() || meta.nlink() > 1) && !seen.insert(meta.ino()))
        {
            return false;
        }
        bytes = bytes.saturating_add(meta.blocks().saturating_mul(512));
        true
    })?;
    Ok(bytes)
}

/// Save active watermark events and return only the newly crossed devices.
fn record_crossings<'a>(
    state: &Path,
    paths: impl IntoIterator<Item = &'a Path>,
    room: &impl Fn() -> bool,
    kept: &[KeptPath],
    cargo: &Allocations,
) -> io::Result<Vec<String>> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let sample =
        |path: &Path| crate::disk_runtime::disk_space(path).map(|space| (space.free, space.total));
    record_measurements(state, paths, now, sample, room, kept, Some(cargo))
}

/// Supply synthetic filesystem readings to the watermark and growth fixtures.
#[cfg(test)]
pub(crate) fn record_sampled<'a>(
    state: &Path,
    paths: impl IntoIterator<Item = &'a Path>,
    now: u64,
    sample: impl Fn(&Path) -> io::Result<(u64, u64)>,
    room: &impl Fn() -> bool,
    kept: &[KeptPath],
) -> io::Result<Vec<String>> {
    record_measurements(state, paths, now, sample, room, kept, None)
}

/// Measure each root once and use its result for watermark, growth and Cargo cap diagnostics.
fn record_measurements<'a>(
    state: &Path,
    paths: impl IntoIterator<Item = &'a Path>,
    now: u64,
    sample: impl Fn(&Path) -> io::Result<(u64, u64)>,
    room: &impl Fn() -> bool,
    kept: &[KeptPath],
    cargo: Option<&Allocations>,
) -> io::Result<Vec<String>> {
    let mut roots = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut complete = true;
    for path in paths {
        let Ok(path) = path.canonicalize() else {
            complete = false;
            continue;
        };
        let Ok(meta) = path.metadata() else {
            complete = false;
            continue;
        };
        if !meta.is_dir() {
            complete = false;
        } else if seen.insert((meta.dev(), meta.ino())) {
            roots.insert(path, meta.dev());
        }
    }
    crate::run::record_io::ensure_private_dir(state)?;
    let file = state.join("disk-watermarks.json");
    let Some(_lease) = crate::cargo_cache::try_exclusive_lease(&file)? else {
        return Ok(vec![]);
    };
    let stored = match fs::read(&file) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut active: BTreeMap<u64, Alert> = match &stored {
        Some(bytes) => serde_json::from_slice(bytes)?,
        None => BTreeMap::new(),
    };
    let mut measured = BTreeMap::new();
    for (path, &device) in roots.iter().take_while(|_| room()) {
        let overlaps = roots
            .keys()
            .any(|other| other != path && other.starts_with(path));
        let cached = kept.iter().find(|row| {
            row.path == *path && row.device == Some(device) && !row.bytes_is_lower_bound
        });
        let cargo_target = cargo.is_some_and(|cargo| cargo.contains(path));
        if let Some(bytes) = cached
            .filter(|_| !overlaps && !cargo_target)
            .and_then(|row| row.bytes)
            .or_else(|| allocated(path, device, &roots, room).ok())
        {
            measured.insert(path.clone(), (device, bytes));
        }
    }
    // The cheap capacity probe is independent of the optional directory scan.
    let capacity = |path: &Path| {
        let within_budget = room();
        let measurement = sample(path)?;
        if within_budget && !room() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "capacity sample exceeded the disk measurement budget",
            ));
        }
        Ok(measurement)
    };
    let crossed = observe(&mut active, &roots, now, capacity, |path, _| {
        if complete {
            measured.get(path).map(|row| row.1)
        } else {
            None
        }
    });
    let updated = serde_json::to_vec(&active)?;
    let mut events = cargo.map_or_else(Vec::new, |cargo| cargo.breaches(&measured));
    if stored
        .as_deref()
        .map_or(!active.is_empty(), |old| old != updated)
    {
        let budget = || crate::cargo_size::in_time(room);
        match crate::run::record_io::atomic_write_private_checked(&file, &updated, &budget) {
            // The crossing is still reported; only its record is late.
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                events.push(format!("watermark record not stored: {error}"));
            }
            written => written?,
        }
    }
    for device in crossed {
        events.push(format!(
            "disk watermark 85% device={device} {}",
            serde_json::to_string(&active[&device])?
        ));
    }
    if complete && !measured.is_empty() && measured.len() == roots.len() {
        match crate::disk_growth::record(&state.join("disk-growth.json"), now, measured, room) {
            Ok(mut growth) => events.append(&mut growth),
            Err(error) => events.push(format!("disk growth unavailable: {error}")),
        }
    }
    Ok(events)
}

/// Sample configured and live Cargo roots, report watermark and cap events, and store shared sizes.
pub fn record_configured(
    state: &Path,
    worktrees: impl IntoIterator<Item = PathBuf>,
    cargo: CargoTargets<'_>,
    scratch: &[PathBuf],
    report: &mut HygieneReport,
    room: impl Fn() -> bool,
) {
    let lock = crate::run::record_io::ensure_private_dir(state)
        .and_then(|()| crate::cargo_cache::try_exclusive_lease(&state.join("disk-measurement")));
    let _measuring = match lock {
        Ok(Some(lock)) => lock,
        other => {
            let reason = other.map_or_else(
                |error| format!("disk watermark unavailable: {error}"),
                |_| "disk not measured: another disk hygiene pass holds the lock".into(),
            );
            report.summary.skipped.push(reason);
            return;
        }
    };
    let shared = cargo.shared;
    let allocations = Allocations::resolve(cargo);
    let roots = configured_paths(worktrees, &[], scratch);
    let paths = allocations
        .paths
        .iter()
        .chain(&roots)
        .map(PathBuf::as_path)
        .filter(|path| {
            path.metadata()
                .is_ok_and(|meta| report.devices.contains_key(&meta.dev()))
        });
    match record_crossings(state, paths, &room, &report.kept, &allocations) {
        Ok(events) => {
            for event in events {
                // A record refused past the budget is a skipped sample, not a disk alarm.
                if event.ends_with(crate::cargo_size::OVERRUN) {
                    report.summary.skipped.push(event);
                    continue;
                }
                report.summary.alarm = true;
                eprintln!("ALERT {event}");
                report.summary.actions.push(event);
            }
        }
        Err(error) => report
            .summary
            .skipped
            .push(format!("disk watermark unavailable: {error}")),
    }
    if !room() {
        let late = "disk samples past the measurement budget are not stored";
        report.summary.skipped.push(late.into());
    }
    // Spawn admission reads these sizes instead of walking the shared caches itself. They come
    // last, so that a large cache does not spend the budget of the samples above.
    for cache in configured_paths([], shared, &[]) {
        if !room() {
            let ended = "cargo sizes not stored: disk measurement budget exhausted";
            report.summary.skipped.push(ended.into());
            break;
        }
        if let Err(error) = crate::cargo_size::publish(state, &cache, &room) {
            let skipped = format!("{}: size not stored: {error}", cache.display());
            report.summary.skipped.push(skipped);
        }
    }
}

/// Select the directories sampled by disk hygiene and oversight.
pub fn configured_paths(
    worktrees: impl IntoIterator<Item = PathBuf>,
    shared: &[PathBuf],
    scratch: &[PathBuf],
) -> Vec<PathBuf> {
    worktrees
        .into_iter()
        .chain(
            shared
                .iter()
                .flat_map(|root| crate::cargo_pool::existing_pool_slots(root)),
        )
        .chain(scratch.iter().cloned())
        .collect()
}

impl HygieneReport {
    /// Finalize the report once. Report writes and alert enqueues have independent results.
    pub fn persist(
        &mut self,
        state: &Path,
        host: impl FnOnce() -> io::Result<String>,
    ) -> (io::Result<Vec<u8>>, io::Result<()>) {
        let alerts = self.pressure_events();
        self.summary.alarm |= self.summary.error.is_some();
        self.summary.freed_bytes = self
            .devices
            .values()
            .map(|row| row.freed_bytes)
            .fold(self.summary.freed_bytes, u64::saturating_add);
        self.summary.skipped.extend(
            self.kept
                .iter()
                .map(|row| format!("{}: {}", display_path(&row.path), row.reason)),
        );
        let report = self
            .report_json()
            .and_then(|row| crate::disk_runtime::write_hygiene_report(state, &row));
        let queued = if alerts.is_empty() {
            Ok(())
        } else {
            host().and_then(|host| {
                let mut queued = Ok(());
                for event in alerts {
                    let device = event["device"].as_u64().unwrap();
                    let result = enqueue_disk_hygiene(state, self.started_at, &host, event)
                        .map_err(|error| io::Error::other(format!("device {device}: {error}")));
                    queued = queued.and(result);
                }
                queued
            })
        };
        (report, queued)
    }
}

#[cfg(test)]
#[path = "disk_watermark_tests.rs"]
mod tests;
