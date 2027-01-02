//! What earlier passes measured and where the last one stopped, kept in the state directory.
use super::{display_path, rank::is_target, Candidate, HygieneReport, Ranked};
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
    #[serde(default)]
    clones_reached: BTreeSet<String>,
    #[serde(default)]
    clone_sizes: BTreeMap<String, Entry>,
}

/// The stored scan of one state directory; without one it holds and writes nothing.
pub(super) struct Scan {
    file: Option<PathBuf>,
    saved: Saved,
    clones: bool,
}

impl Scan {
    /// Read the stored scan and report a position that cannot be reused.
    pub fn load(state: Option<&Path>, report: &mut HygieneReport, clones: bool) -> Self {
        let file = state.map(|state| state.join(FILE));
        let saved = file.as_deref().map_or_else(|| Ok(Saved::default()), read);
        let saved = saved.unwrap_or_else(|error| {
            let message = format!("scan state reset: {error}");
            if !report.summary.skipped.contains(&message) {
                report.summary.skipped.push(message);
            }
            Saved::default()
        });
        Self {
            file,
            saved,
            clones,
        }
    }

    /// Start with targets still due a turn, largest stored size first.
    pub fn order(&mut self, candidates: &mut [Candidate], complete_inventory: bool) {
        let targets: BTreeSet<_> = candidates
            .iter()
            .filter(|item| is_target(item))
            .map(|item| display_path(&item.path))
            .collect();
        let reached = self.reached();
        reached.retain(|path| targets.contains(path));
        if complete_inventory && targets.is_subset(reached) {
            reached.clear();
        }
        candidates.sort_by_cached_key(|item| {
            let target = is_target(item);
            let hint = target.then(|| self.entry(&item.path)).flatten();
            (
                !target,
                self.passed(item, target),
                Reverse(hint.map(|entry| entry.bytes)),
            )
        });
    }

    /// Whether an earlier pass already came as far as this candidate.
    pub fn passed(&self, item: &Candidate, target: bool) -> bool {
        if target {
            let reached = if self.clones {
                &self.saved.clones_reached
            } else {
                &self.saved.targets_reached
            };
            return reached.contains(&display_path(&item.path));
        }
        self.saved
            .cursor
            .as_deref()
            .is_some_and(|cursor| item.path.as_path() <= Path::new(cursor))
    }

    fn reached(&mut self) -> &mut BTreeSet<String> {
        if self.clones {
            &mut self.saved.clones_reached
        } else {
            &mut self.saved.targets_reached
        }
    }

    fn entry(&self, path: &Path) -> Option<&Entry> {
        let sizes = if self.clones {
            &self.saved.clone_sizes
        } else {
            &self.saved.entries
        };
        sizes.get(path.to_str()?)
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
        let sizes = if self.clones {
            &mut self.saved.clone_sizes
        } else {
            &mut self.saved.entries
        };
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
            sizes.insert(path.to_owned(), entry);
        }
    }

    /// Advance only past items whose measurement or exclusion was settled.
    pub fn advance(&mut self, rows: &[(Candidate, Ranked)]) {
        self.reached().extend(
            rows.iter()
                .filter(|(_, row)| row.target && done(row))
                .map(|(item, _)| display_path(&item.path)),
        );
        let mut others: Vec<_> = rows.iter().filter(|(_, row)| !row.target).collect();
        others.sort_by_key(|(item, row)| (row.wrapped, &item.path));
        if let Some((item, _)) = others.into_iter().take_while(|(_, row)| done(row)).last() {
            self.saved.cursor = item.path.to_str().map(str::to_owned);
        }
    }

    /// Write the scan atomically, without the entries of directories that are gone.
    pub fn save(&mut self) -> io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        for sizes in [&mut self.saved.entries, &mut self.saved.clone_sizes] {
            sizes.retain(|path, _| fs::symlink_metadata(path).is_ok());
        }
        let bytes = serde_json::to_vec(&self.saved)?;
        crate::run::record_io::atomic_write_private(file, &bytes)
    }
}

fn done(row: &Ranked) -> bool {
    !row.late
        && match row.reason {
            Some("young") => row.measured || row.cached.is_some(),
            Some(
                "protected_project"
                | "unrecognized"
                | "symlink"
                | "vanished"
                | "covered"
                | "busy"
                | "leased"
                | "unsafe"
                | "hand_writer_root"
                | "parked_output_protected",
            ) => true,
            None | Some("floor_met" | "hand_writer_report_only") => {
                row.complete() || row.cached.is_some()
            }
            _ => false,
        }
}

fn read(file: &Path) -> io::Result<Saved> {
    let input = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
    {
        Ok(input) if input.metadata()?.is_file() => input,
        Ok(_) => return Err(io::Error::other("scan state is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Saved::default()),
        Err(error) => return Err(error),
    };
    let saved: Saved = serde_json::from_reader(io::BufReader::new(input))?;
    if saved
        .cursor
        .iter()
        .chain(&saved.targets_reached)
        .chain(&saved.clones_reached)
        .any(|path| !Path::new(path).is_absolute())
    {
        return Err(io::Error::other("non-absolute scan position"));
    }
    Ok(saved)
}

fn now() -> u64 {
    UNIX_EPOCH.elapsed().unwrap_or_default().as_secs()
}

#[cfg(test)]
#[path = "disk_hygiene_scan_state_tests.rs"]
mod tests;
