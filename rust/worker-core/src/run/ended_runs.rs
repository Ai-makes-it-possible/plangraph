//! The run records of one computer, read without opening an ended one twice.
//!
//! A run whose status releases its ownership holds no writer place, no item and no file. Such a
//! record is read once and then known by what `stat` says of its file: inode, size and both
//! times. Every writer of a record replaces or rewrites the file, so a reopened run (a resume or
//! a continuation) no longer matches and is read again. The index is a cache: without it, or with
//! one that cannot be read, every record is read.

use super::record::{releases_ownership, valid_item_key};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;

/// Inode, size, modification time and change time of a record file.
type Stamp = (u64, u64, i64, i64);

#[cfg(unix)]
fn stamp(meta: &std::fs::Metadata) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let nanos = |seconds: i64, part: i64| seconds.saturating_mul(1_000_000_000) + part;
    Some((
        meta.ino(),
        meta.size(),
        nanos(meta.mtime(), meta.mtime_nsec()),
        nanos(meta.ctime(), meta.ctime_nsec()),
    ))
}

/// Without an inode a replaced file cannot be told from the one read, so every record is read.
#[cfg(not(unix))]
fn stamp(_: &std::fs::Metadata) -> Option<Stamp> {
    None
}

/// What is kept of one ended record: the facts that can make a caller ask for it again.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Ended {
    stamp: Stamp,
    run_id: String,
    status: String,
    writer_status_path: Option<String>,
}

/// The ended records already read, by the name of their run folder.
#[derive(Debug, Default)]
pub struct Index {
    entries: BTreeMap<String, Ended>,
    changed: bool,
}

impl Index {
    /// The stored index; an absent or damaged one is empty.
    pub fn load(path: &Path) -> Self {
        let entries = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            entries,
            changed: false,
        }
    }

    /// Store what a scan learnt; nothing is written when it learnt nothing.
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        if self.changed {
            let bytes = serde_json::to_vec(&self.entries)?;
            super::record_io::atomic_write_private(path, &bytes)?;
            self.changed = false;
        }
        Ok(())
    }
}

/// Ended records a caller has to see in full.
#[derive(Debug, Default)]
pub struct Wanted {
    /// Runs named by their id.
    pub ids: BTreeSet<String>,
    /// Runs named by the status file their writer reports to.
    pub status_paths: BTreeSet<String>,
}

/// A record that is there and cannot be used: its run folder and the kind of the fault.
#[derive(Clone, Debug, PartialEq)]
pub struct Unreadable {
    pub run: String,
    pub kind: String,
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.run.is_empty() {
            write!(f, "run folder list: {}", self.kind)
        } else {
            write!(f, "run record {}: {}", self.run, self.kind)
        }
    }
}

/// One look at the records of a computer.
#[derive(Debug, Default)]
pub struct Scan {
    /// The records that may still hold a place and the wanted ones, newest start first.
    pub rows: Vec<Value>,
    /// The run id of every record the spawner's listing would show, ended ones included.
    pub ids: BTreeSet<String>,
    /// The first record, by folder name, that cannot be read or lacks its id or status.
    pub unreadable: Option<Unreadable>,
}

impl Scan {
    fn fault(&mut self, run: &str, kind: impl ToString) {
        if self.unreadable.as_ref().is_none_or(|seen| run < &*seen.run) {
            self.unreadable = Some(Unreadable {
                run: run.into(),
                kind: kind.to_string(),
            });
        }
    }
}

/// The fault of a record that has no usable id and status.
fn lacks(row: &Value) -> Option<&'static str> {
    let text = |name: &str| row[name].as_str().is_some_and(|value| !value.is_empty());
    match () {
        () if !row.is_object() => Some("not_an_object"),
        () if !text("run_id") => Some("missing_run_id"),
        () if !text("status") => Some("missing_status"),
        () => None,
    }
}

/// The status file the writer of `row` reports to, on the record or on its card.
fn status_path(row: &Value) -> Option<&str> {
    row["writer_status_path"]
        .as_str()
        .or_else(|| row["card"]["writer_status_path"].as_str())
}

/// The runs a record hands its work to.
fn successors(row: &Value) -> impl Iterator<Item = &str> {
    ["child_run_id", "continuation_run_id"]
        .into_iter()
        .filter_map(|name| row[name].as_str())
}

/// The record in `file`, with the item key its completion names when it has none itself.
fn read(file: &Path) -> Result<Option<Value>, String> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.kind().to_string()),
    };
    let mut row: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_json")?;
    if row.is_object() && row["item_key"].is_null() {
        let item = row["completion"]["item"].clone();
        if item.as_str().is_some_and(valid_item_key) {
            row["item_key"] = item;
        }
    }
    Ok(Some(row))
}

/// Look at every record below `runs`. A record is left out of the rows only when its status
/// releases its ownership, `may_skip` agrees and nothing in `wanted` names it or leads to it.
pub fn scan(
    runs: &Path,
    index: &mut Index,
    wanted: &Wanted,
    may_skip: impl Fn(&Value) -> bool,
) -> Scan {
    let mut found = Scan::default();
    let entries = match std::fs::read_dir(runs) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return found,
        Err(error) => {
            found.fault("", error.kind());
            return found;
        }
    };
    let mut seen = BTreeSet::new();
    // Ended records left unread, by run id: a successor named later is read after all.
    let mut left = BTreeMap::new();
    let mut next = BTreeSet::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                found.fault("", error.kind());
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let file = entry.path().join("record.json");
        let meta = match std::fs::metadata(&file) {
            Ok(meta) => meta,
            Err(error) => {
                if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
                    found.fault(&name, error.kind());
                }
                continue;
            }
        };
        // The spawner lists the folders named `run-`; any other one is still checked.
        let listed = name.starts_with("run-");
        let stamp = stamp(&meta);
        if let Some(known) = index.entries.get(&name) {
            let asked = wanted.ids.contains(&known.run_id)
                || known
                    .writer_status_path
                    .as_ref()
                    .is_some_and(|path| wanted.status_paths.contains(path));
            if stamp == Some(known.stamp) && releases_ownership(&known.status) && !asked {
                if listed {
                    found.ids.insert(known.run_id.clone());
                    left.insert(known.run_id.clone(), file);
                }
                seen.insert(name);
                continue;
            }
        }
        // The stamp is taken before the read: a record replaced in between is read again.
        let row = match read(&file) {
            Ok(Some(row)) => row,
            Ok(None) => continue,
            Err(kind) => {
                found.fault(&name, kind);
                continue;
            }
        };
        let fault = lacks(&row);
        if let Some(kind) = fault {
            found.fault(&name, kind);
        }
        let Some(run_id) = row["run_id"].as_str().map(str::to_owned) else {
            continue;
        };
        let status = row["status"].as_str().unwrap_or_default();
        let ended = fault.is_none() && releases_ownership(status) && may_skip(&row);
        if let Some(stamp) = stamp.filter(|_| ended) {
            let known = Ended {
                stamp,
                run_id: run_id.clone(),
                status: status.into(),
                writer_status_path: status_path(&row).map(str::to_owned),
            };
            if index.entries.get(&name) != Some(&known) {
                index.entries.insert(name.clone(), known);
                index.changed = true;
            }
            seen.insert(name.clone());
        }
        if !listed {
            continue;
        }
        found.ids.insert(run_id.clone());
        let asked = wanted.ids.contains(&run_id)
            || status_path(&row).is_some_and(|path| wanted.status_paths.contains(path));
        if asked {
            next.extend(successors(&row).map(str::to_owned));
        }
        if !ended || asked {
            found.rows.push(row);
        } else {
            left.insert(run_id, file);
        }
    }
    // The runs a wanted run handed its work to, however long the chain.
    while let Some(id) = next.pop_first() {
        let Some(file) = left.remove(&id) else {
            continue;
        };
        if let Ok(Some(row)) = read(&file) {
            next.extend(successors(&row).map(str::to_owned));
            found.rows.push(row);
        }
    }
    let kept = index.entries.len();
    index.entries.retain(|name, _| seen.contains(name));
    index.changed |= index.entries.len() != kept;
    let started = |row: &Value| row["started"].as_f64().unwrap_or(0.0);
    found.rows.sort_by(|a, b| started(b).total_cmp(&started(a)));
    found
}

#[cfg(test)]
mod tests;
