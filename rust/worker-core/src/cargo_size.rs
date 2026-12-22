//! The size of a Cargo target: stored by the steps that measure it outside of any admission,
//! walked only for a trim or deletion.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The longest a caller waits for an answer, whatever the file system does.
pub const LIMIT: Duration = Duration::from_secs(10);
/// An older measurement counts as none. Disk hygiene stores one every 30 minutes.
const STALE_AFTER_SECS: u64 = 3600;

/// One measurement, stored in the account's state folder under the digest of the target path.
#[derive(Debug, Serialize, Deserialize)]
struct Measurement {
    /// Device, inode and creation time: a replaced directory has no measurement.
    identity: (u64, u64, u64),
    bytes: u64,
    measured_at: u64,
}

/// An answer about a target.
#[derive(Debug, PartialEq, Eq)]
pub enum Reading {
    /// No target, so no bytes.
    Absent,
    /// Walked during this call.
    Walked(u64),
    /// The stored measurement and its age in seconds.
    Stored { bytes: u64, age: u64 },
    /// No stored measurement of this directory that is recent enough.
    Unmeasured,
}

/// The size of `target`, answered within `limit`.
///
/// The measurement stored under `state` answers without a walk. While the target is leased
/// exclusively, as for a trim or a deletion, only a walk made now answers, and it is stored.
pub fn size(state: &Path, target: &Path, limit: Duration) -> io::Result<Reading> {
    size_with(state, target, limit, allocated_bytes)
}

fn size_with(
    state: &Path,
    target: &Path,
    limit: Duration,
    walk: impl FnOnce(&Path) -> io::Result<u64> + Send + 'static,
) -> io::Result<Reading> {
    let (done, answer) = mpsc::channel();
    let (state, asked) = (state.to_path_buf(), target.to_path_buf());
    thread::Builder::new()
        .name("cargo-size".into())
        .spawn(move || {
            let _ = done.send(read(&state, &asked, walk));
        })?;
    answer.recv_timeout(limit).unwrap_or_else(|_| {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "cargo target size of {} has no reading within the limit; nothing is deleted",
                target.display()
            ),
        ))
    })
}

/// One reading; every file system call of [`size`] is made here, on the thread it gives up.
fn read(
    state: &Path,
    target: &Path,
    walk: impl FnOnce(&Path) -> io::Result<u64>,
) -> io::Result<Reading> {
    let target = match target.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Reading::Absent),
        Err(error) => return Err(error),
    };
    // Trims and deletions hold the target's lease exclusively. Holding it shared while the
    // record is read keeps one from starting between the check and the value.
    if let Some(_shared) = crate::cargo_cache::try_shared_lease(&target)? {
        return Ok(stored(state, &target));
    }
    let started = SystemTime::now();
    let bytes = walk(&target)
        .map_err(|error| io::Error::new(error.kind(), format!("{error}; nothing is deleted")))?;
    // The walk decides this trim whether or not later starts get to read it.
    if let Err(error) = store(state, &target, bytes, started) {
        eprintln!("cargo size of {} not stored: {error}", target.display());
    }
    Ok(Reading::Walked(bytes))
}

fn load(state: &Path, target: &Path) -> Option<Measurement> {
    let identity = identity(target).ok()?;
    let row: Measurement = serde_json::from_slice(&fs::read(record(state, target)).ok()?).ok()?;
    (row.identity == identity).then_some(row)
}

fn stored(state: &Path, target: &Path) -> Reading {
    load(state, target)
        .map(|row| (row.bytes, now().saturating_sub(row.measured_at)))
        .filter(|&(_, age)| age <= STALE_AFTER_SECS)
        .map_or(Reading::Unmeasured, |(bytes, age)| Reading::Stored {
            bytes,
            age,
        })
}

/// Store `bytes`, measured from `started` on, as the size of `target` under `state`; the steps
/// that measure a target call it. A measurement started later is not replaced.
pub fn store(state: &Path, target: &Path, bytes: u64, started: SystemTime) -> io::Result<()> {
    let target = target.canonicalize()?;
    let row = Measurement {
        identity: identity(&target)?,
        bytes,
        measured_at: seconds(started),
    };
    let newer = |old: Measurement| old.measured_at > row.measured_at && old.measured_at <= now();
    if load(state, &target).is_some_and(newer) {
        return Ok(());
    }
    crate::run::record_io::atomic_write_private(&record(state, &target), &serde_json::to_vec(&row)?)
}

/// `<state>/cargo-size/<digest of the canonical target path>.json`.
fn record(state: &Path, target: &Path) -> PathBuf {
    let digest = Sha256::digest(target.as_os_str().as_encoded_bytes());
    state.join("cargo-size").join(format!("{digest:x}.json"))
}

/// Visit `root` and everything under it while there is `room`; `visit` says whether to read a
/// directory's entries. A path that vanished before its metadata was read is skipped.
pub(crate) fn walk(
    root: &Path,
    room: &dyn Fn() -> bool,
    vanished_dirs_ok: bool,
    visit: &mut dyn FnMut(&Path, &fs::Metadata) -> bool,
) -> io::Result<()> {
    let check = || {
        room().then_some(()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::TimedOut, "disk measurement budget exhausted")
        })
    };
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        check()?;
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !visit(&path, &meta) || !meta.is_dir() {
            continue;
        }
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) if vanished_dirs_ok && error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            check()?;
            pending.push(entry?.path());
        }
    }
    Ok(())
}

/// Allocated file bytes under `root`, each inode once, links not followed.
fn allocated_bytes(root: &Path) -> io::Result<u64> {
    allocated_bytes_seeing(root, |_| {})
}

fn allocated_bytes_seeing(root: &Path, mut reached: impl FnMut(&Path)) -> io::Result<u64> {
    let mut seen = HashSet::new();
    let mut bytes = 0u64;
    // Cargo renames and unlinks temporary files and directories during builds.
    walk(root, &|| true, true, &mut |path, meta| {
        reached(path);
        if !meta.is_dir() && !meta.is_symlink() {
            bytes = bytes.saturating_add(file_bytes(meta, &mut seen));
        }
        true
    })?;
    Ok(bytes)
}

/// What one file adds: its blocks, or nothing for a hard link already counted.
#[cfg(unix)]
fn file_bytes(meta: &fs::Metadata, seen: &mut HashSet<(u64, u64)>) -> u64 {
    use std::os::unix::fs::MetadataExt;
    if meta.nlink() > 1 && meta.ino() != 0 && !seen.insert((meta.dev(), meta.ino())) {
        return 0;
    }
    meta.blocks().saturating_mul(512)
}

/// Hosts without block counts add the file length.
#[cfg(not(unix))]
fn file_bytes(meta: &fs::Metadata, _: &mut HashSet<(u64, u64)>) -> u64 {
    meta.len()
}

/// What tells a directory from a later one of the same name.
fn identity(target: &Path) -> io::Result<(u64, u64, u64)> {
    let meta = fs::metadata(target)?;
    let created = meta
        .created()
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |at| at.as_nanos() as u64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((meta.dev(), meta.ino(), created))
    }
    #[cfg(not(unix))]
    Ok((0, 0, created))
}

fn now() -> u64 {
    seconds(SystemTime::now())
}

fn seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |at| at.as_secs())
}

#[cfg(test)]
#[path = "cargo_size_tests.rs"]
mod tests;
