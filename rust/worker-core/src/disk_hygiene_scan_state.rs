//! What earlier passes measured and where the last one stopped, kept in the state directory.
use super::{rank::is_target, Candidate, HygieneReport, Ranked};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs, io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

const FILE: &str = "disk-hygiene-scan.json";
/// An older stored size only orders the candidates; the directory is measured again.
const FRESH: Duration = Duration::from_secs(24 * 3600);

#[derive(Serialize, Deserialize)]
struct Entry {
    device: u64,
    inode: u64,
    mtime: (i64, i64),
    bytes: u64,
    complete: bool,
    measured_at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    entries: BTreeMap<String, Entry>,
    cursor: Option<String>,
    #[serde(default)]
    targets_reached: BTreeSet<String>,
}

/// The stored scan of one state directory; without one it holds and writes nothing.
pub(super) struct Scan {
    file: Option<PathBuf>,
    saved: Saved,
}

impl Scan {
    /// Read the stored scan and explain why an invalid position was discarded.
    pub fn load(state: Option<&Path>, report: &mut HygieneReport) -> Self {
        let file = state.map(|state| state.join(FILE));
        let saved = file.as_deref().map_or_else(|| Ok(Saved::default()), read);
        let saved = saved.unwrap_or_else(|error| {
            report
                .summary
                .skipped
                .push(format!("scan state reset: {error}"));
            Saved::default()
        });
        Self { file, saved }
    }

    /// Resume the unfinished target round and wrap a completed round once the inventory is usable.
    pub fn order(&mut self, candidates: &mut [Candidate], inventory_available: bool) {
        if inventory_available
            && candidates
                .iter()
                .filter(|item| is_target(item))
                .all(|item| self.target_reached(&item.path))
        {
            self.saved.targets_reached.clear();
        }
        candidates.sort_by_cached_key(|item| {
            let target = is_target(item);
            let wrapped = if target {
                self.target_reached(&item.path)
            } else {
                self.passed(&item.path)
            };
            (
                !target,
                wrapped,
                !item.hand_writer,
                Reverse(target.then(|| self.hint(&item.path)).flatten()),
            )
        });
    }

    /// Whether this target already got a turn in the current round.
    pub fn target_reached(&self, path: &Path) -> bool {
        path.to_str()
            .is_some_and(|path| self.saved.targets_reached.contains(path))
    }

    /// Use the last measurement to order work, including after an identity change.
    pub fn hint(&self, path: &Path) -> Option<u64> {
        self.entry(path).map(|entry| entry.bytes)
    }

    /// Advance past targets whose protection or measurement got a turn in the ranking budget.
    pub fn advance_targets(&mut self, rows: &[(Candidate, Ranked)]) {
        self.saved.targets_reached.extend(
            rows.iter()
                .filter(|(_, row)| {
                    row.target
                        && !row.late
                        && row.reason != Some("run_budget")
                        && (row.reason.is_some() || row.measured || row.cached.is_some())
                })
                .filter_map(|(item, _)| item.path.to_str().map(str::to_owned)),
        );
    }

    /// Whether an earlier pass already came as far as `path`.
    pub fn passed(&self, path: &Path) -> bool {
        let cursor = self.saved.cursor.as_deref();
        cursor.is_some_and(|cursor| path <= Path::new(cursor))
    }

    /// The stored entry of `path`.
    fn entry(&self, path: &Path) -> Option<&Entry> {
        self.saved.entries.get(path.to_str()?)
    }

    /// The stored size of a directory unchanged since a complete measurement of the last day.
    pub fn unchanged(&self, path: &Path) -> Option<u64> {
        let entry = self.entry(path)?;
        let meta = fs::symlink_metadata(path).ok()?;
        let same = (meta.dev(), meta.ino(), (meta.mtime(), meta.mtime_nsec()))
            == (entry.device, entry.inode, entry.mtime);
        let recent = now().saturating_sub(entry.measured_at) < FRESH.as_secs();
        (entry.complete && same && recent).then_some(entry.bytes)
    }

    /// Take the measurements this pass made of `rows`.
    pub fn record(&mut self, rows: &[(Candidate, Ranked)]) {
        for (item, row) in rows.iter().filter(|(_, row)| row.measured) {
            let (Some(path), Ok(meta)) = (item.path.to_str(), fs::symlink_metadata(&item.path))
            else {
                continue;
            };
            let entry = Entry {
                device: meta.dev(),
                inode: meta.ino(),
                mtime: (meta.mtime(), meta.mtime_nsec()),
                bytes: row.walk.bytes,
                complete: row.walk.complete,
                measured_at: now(),
            };
            self.saved.entries.insert(path.to_owned(), entry);
        }
    }

    /// Keep the point this pass came to as the start of the next one.
    pub fn stopped_at(&mut self, path: Option<PathBuf>) {
        if let Some(path) = path.as_deref().and_then(Path::to_str) {
            self.saved.cursor = Some(path.to_owned());
        }
    }

    /// Write the scan atomically, without the entries of directories that are gone.
    pub fn save(&mut self) -> io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let entries = &mut self.saved.entries;
        entries.retain(|path, _| fs::symlink_metadata(path).is_ok());
        self.saved
            .targets_reached
            .retain(|path| fs::symlink_metadata(path).is_ok());
        let bytes = serde_json::to_vec(&self.saved)?;
        crate::run::record_io::atomic_write_private(file, &bytes)
    }
}

/// Seconds since the epoch.
fn now() -> u64 {
    UNIX_EPOCH.elapsed().unwrap_or_default().as_secs()
}

/// A missing file starts fresh. A malformed or relative position must be reported.
fn read(file: &Path) -> io::Result<Saved> {
    let input = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
    {
        Ok(input) => input,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Saved::default()),
        Err(error) => return Err(error),
    };
    if !input.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "scan state is not a regular file",
        ));
    }
    let saved: Saved = serde_json::from_reader(io::BufReader::new(input))?;
    if saved
        .cursor
        .iter()
        .chain(&saved.targets_reached)
        .any(|path| !Path::new(path).is_absolute())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "non-absolute scan position",
        ));
    }
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Instant, SystemTime};

    /// An inventory failure leaves unfinished targets at the front on a healthy restart.
    #[test]
    fn inventory_failure_does_not_advance_the_target_round() {
        use super::super::{reclaim_with_final_protection, Budget, ReclaimChecks};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let candidates = ["first", "next"].map(|name| {
            let path = root.join(name).join("target");
            fs::create_dir_all(&path).unwrap();
            Candidate::new(path, root.to_path_buf(), SystemTime::now()).unwrap()
        });
        let mut report = HygieneReport::new(Duration::ZERO, false);
        let mut scan = Scan::load(Some(root), &mut report);
        let first = candidates[0].path.to_str().unwrap().to_owned();
        scan.saved.targets_reached.insert(first.clone());
        scan.save().unwrap();

        let budget = Budget::new(Instant::now(), &Instant::now);
        let probed = std::cell::RefCell::new(Vec::new());
        let protection = |item: &Candidate, _| {
            probed.borrow_mut().push(item.path.clone());
            Ok(Some("young"))
        };
        let pass = |report: &mut HygieneReport, inventory: &dyn Fn(Instant) -> _| {
            reclaim_with_final_protection(
                report,
                candidates.to_vec(),
                &budget,
                &ReclaimChecks {
                    protection: &protection,
                    inventory,
                    space: &|_| Ok(0),
                },
                &protection,
                Some(root),
            )
        };
        assert!(!pass(&mut report, &|_| Err(io::Error::other(
            "reader failed"
        ))));
        assert!(probed.borrow().is_empty());
        assert_eq!(
            read(&root.join(FILE)).unwrap().targets_reached,
            BTreeSet::from([first])
        );

        let mut report = HygieneReport::new(Duration::ZERO, false);
        assert!(pass(&mut report, &|_| Ok(Default::default())));
        assert_eq!(probed.borrow()[0], candidates[1].path);
    }

    /// A restarted scan reaches the next target even after the earlier target changes size.
    #[test]
    fn resumes_targets_in_saved_size_order_and_wraps() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let item = |name: &str, writer| {
            let path = root.join(name).join("target");
            fs::create_dir_all(&path).unwrap();
            let mut item = Candidate::new(path, root.to_path_buf(), SystemTime::now()).unwrap();
            item.hand_writer = writer;
            item
        };
        let old = item("old-worktree", false);
        let small = item("small-writer", true);
        let large = item("large-writer", true);
        let unknown = item("unknown-writer", true);
        let mut ordered = [old, unknown, small, large];
        let [old, unknown, small, large] = ordered.each_ref().map(|item| item.path.clone());
        let file = root.join(FILE);
        fs::write(&file, serde_json::json!({
            "entries": {
                (small.to_str().unwrap()): {"bytes": 5, "device": 0, "inode": 0, "mtime": [0, 0], "complete": true, "measured_at": 0},
                (large.to_str().unwrap()): {"bytes": 10, "device": 0, "inode": 0, "mtime": [0, 0], "complete": true, "measured_at": 0},
                (old.to_str().unwrap()): {"bytes": 20, "device": 0, "inode": 0, "mtime": [0, 0], "complete": true, "measured_at": 0}
            }
        }).to_string()).unwrap();
        let mut report = HygieneReport::new(Duration::ZERO, false);
        let mut scan = Scan::load(Some(root), &mut report);
        scan.order(&mut ordered, true);
        assert_eq!(
            ordered.each_ref().map(|item| &item.path),
            [&large, &small, &unknown, &old]
        );

        let reached = |item: Candidate| {
            (
                item,
                Ranked {
                    target: true,
                    reason: Some("young"),
                    ..Ranked::default()
                },
            )
        };
        scan.advance_targets(&[reached(ordered[0].clone())]);
        scan.saved
            .entries
            .get_mut(large.to_str().unwrap())
            .unwrap()
            .bytes = 3;
        scan.save().unwrap();
        let mut restarted = Scan::load(Some(root), &mut report);
        restarted.order(&mut ordered, true);
        assert_eq!(
            ordered.each_ref().map(|item| &item.path),
            [&small, &unknown, &old, &large]
        );
        restarted.advance_targets(&ordered.clone().map(reached));
        restarted.order(&mut ordered, true);
        assert_eq!(
            ordered.each_ref().map(|item| &item.path),
            [&small, &large, &unknown, &old]
        );
    }
}
