//! What earlier passes measured and where the last one stopped, kept in the state directory.
use super::{rank::is_target, Candidate, Ranked};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    fs, io,
    os::unix::fs::MetadataExt,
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
}

/// The stored scan of one state directory; without one it holds and writes nothing.
pub(super) struct Scan {
    file: Option<PathBuf>,
    saved: Saved,
}

impl Scan {
    /// Read the stored scan. A file that cannot be read or understood counts as empty.
    pub fn load(state: Option<&Path>) -> Self {
        let file = state.map(|state| state.join(FILE));
        let read = file.as_ref().and_then(|file| fs::read(file).ok());
        let saved = read.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self {
            file,
            saved: saved.unwrap_or_default(),
        }
    }

    /// Put targets first, by their stored size, then those an earlier pass has not come to.
    /// Candidates that are alike keep the order they were discovered in.
    pub fn order(&self, candidates: &mut [Candidate]) {
        candidates.sort_by_cached_key(|item| {
            let target = is_target(item);
            let hint = target.then(|| self.entry(&item.path)).flatten();
            let wrapped = !target && self.passed(&item.path);
            (!target, Reverse(hint.map(|entry| entry.bytes)), wrapped)
        });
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
        let bytes = serde_json::to_vec(&self.saved)?;
        crate::run::record_io::atomic_write_private(file, &bytes)
    }
}

/// Seconds since the epoch.
fn now() -> u64 {
    UNIX_EPOCH.elapsed().unwrap_or_default().as_secs()
}
