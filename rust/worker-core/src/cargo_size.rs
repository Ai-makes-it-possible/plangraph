//! The size of a Cargo target: stored by the disk hygiene pass alone, removed by every step
//! about to delete something, and walked only for a trim or deletion.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The longest a caller waits for an answer, whatever the file system does.
pub const LIMIT: Duration = Duration::from_secs(10);
/// An older measurement counts as none. Disk hygiene stores one every 30 minutes.
const STALE_AFTER_SECS: u64 = 3600;

/// The longest one writer of a record waits for another.
const LOCK_LIMIT: Duration = Duration::from_secs(1);

/// What the account's state folder holds about a target, under the digest of its path.
#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// When a step last announced a deletion in the target, in nanoseconds.
    reset_at: u64,
    size: Option<Measurement>,
}

#[derive(Serialize, Deserialize)]
struct Measurement {
    /// Device, inode and creation time: a replaced directory has no measurement.
    identity: (u64, u64, u64),
    bytes: u64,
    /// The start of its walk, in nanoseconds.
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
/// exclusively, as for a trim or a deletion, only a walk made now answers; it is not stored.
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
    // The holder of the lease is about to delete.
    reset(state, &target, None)
        .and_then(|()| walk(&target))
        .map(Reading::Walked)
        .map_err(|error| io::Error::new(error.kind(), format!("{error}; nothing is deleted")))
}

fn load(state: &Path, target: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(record(state, target)).ok()?).ok()
}

fn stored(state: &Path, target: &Path) -> Reading {
    load(state, target)
        .and_then(|row| row.size)
        .filter(|row| identity(target).ok() == Some(row.identity))
        .map(|row| {
            let age = now().saturating_sub(row.measured_at);
            (row.bytes, Duration::from_nanos(age).as_secs())
        })
        .filter(|&(_, age)| age <= STALE_AFTER_SECS)
        .map_or(Reading::Unmeasured, |(bytes, age)| Reading::Stored {
            bytes,
            age,
        })
}

/// Measure the shared cache `target` while there is `room` and store its size; in production
/// only the periodic disk hygiene pass calls this, under its one measurement lock. A deletion
/// announced or a directory replaced since the walk began discards the result.
pub fn publish(state: &Path, target: &Path, room: &dyn Fn() -> bool) -> io::Result<()> {
    publish_walking(state, target, room, |root| {
        allocated_bytes_seeing(root, room, |_| {})
    })
}

fn publish_walking(
    state: &Path,
    target: &Path,
    room: &dyn Fn() -> bool,
    walk: impl FnOnce(&Path) -> io::Result<u64>,
) -> io::Result<()> {
    let target = match target.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    // A deletion during the walk can only reset a record that exists.
    update(state, &target, room, |_| {})?;
    let (started, before) = (now(), identity(&target)?);
    let bytes = walk(&target)?;
    update(state, &target, room, |row| {
        if row.reset_at < started && identity(&target).ok() == Some(before) {
            row.size = Some(Measurement {
                identity: before,
                bytes,
                measured_at: started,
            });
        }
    })
}

/// Announce a deletion at or under `path`, before it starts: the stored size of every
/// directory holding it goes, and a walk already under way is not stored. An error means a
/// reset was not recorded: the caller must not delete.
pub(crate) fn reset(state: &Path, path: &Path, end: Option<Instant>) -> io::Result<()> {
    let room = || crate::cleanup_policy::in_time(end).is_ok();
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    for held in path.ancestors() {
        if !record(state, held).try_exists()? {
            continue;
        }
        let change = |row: &mut Record| {
            *row = Record {
                reset_at: now(),
                size: None,
            }
        };
        update(state, held, &room, change).map_err(|error| {
            let told = format!("cargo size of {} not reset: {error}", held.display());
            io::Error::new(error.kind(), told)
        })?;
    }
    Ok(())
}

/// Rewrite the record of `target` under the short lock that resets and measurements share.
/// Without `room` neither the lock is taken nor the record published.
fn update(
    state: &Path,
    target: &Path,
    room: &dyn Fn() -> bool,
    change: impl FnOnce(&mut Record),
) -> io::Result<()> {
    let file = record(state, target);
    crate::run::record_io::ensure_private_dir(&state.join("cargo-size"))?;
    let give_up = Instant::now() + LOCK_LIMIT;
    let _lock = loop {
        in_time(room)?;
        if let Some(lock) = crate::cargo_cache::try_exclusive_lease(&file)? {
            break lock;
        }
        if Instant::now() >= give_up {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(5));
    };
    let mut row = load(state, target).unwrap_or_default();
    change(&mut row);
    let bytes = serde_json::to_vec(&row)?;
    crate::run::record_io::atomic_write_private_checked(&file, &bytes, &|| in_time(room))
}

/// `<state>/cargo-size/<digest of the canonical target path>.json`.
fn record(state: &Path, target: &Path) -> PathBuf {
    let digest = Sha256::digest(target.as_os_str().as_encoded_bytes());
    state.join("cargo-size").join(format!("{digest:x}.json"))
}

/// What an overrun of the measurement deadline says.
pub(crate) const OVERRUN: &str = "disk measurement budget exhausted";

/// The error of a measurement whose deadline has passed.
pub(crate) fn in_time(room: &dyn Fn() -> bool) -> io::Result<()> {
    room()
        .then_some(())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, OVERRUN))
}

/// Visit `root` and everything under it while there is `room`; `visit` says whether to read a
/// directory's entries. A path that vanished before its metadata was read is skipped.
pub(crate) fn walk(
    root: &Path,
    room: &dyn Fn() -> bool,
    vanished_dirs_ok: bool,
    visit: &mut dyn FnMut(&Path, &fs::Metadata) -> bool,
) -> io::Result<()> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        in_time(room)?;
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
            in_time(room)?;
            pending.push(entry?.path());
        }
    }
    Ok(())
}

/// A directory removed after its metadata was read is expected only in a live walk.
#[cfg(test)]
#[test]
fn walk_tolerates_a_vanishing_target_subdirectory_only_when_live() {
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("debug");
    let walk_once = |live| {
        fs::create_dir(&child).unwrap();
        walk(root.path(), &|| true, live, &mut |path, _| {
            if path == child {
                fs::remove_dir(path).unwrap();
            }
            true
        })
    };
    assert!(walk_once(true).is_ok());
    assert_eq!(
        walk_once(false).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

/// Allocated file bytes under `root`, each inode once, links not followed.
fn allocated_bytes(root: &Path) -> io::Result<u64> {
    allocated_bytes_seeing(root, &|| true, |_| {})
}

fn allocated_bytes_seeing(
    root: &Path,
    room: &dyn Fn() -> bool,
    mut reached: impl FnMut(&Path),
) -> io::Result<u64> {
    let mut seen = HashSet::new();
    let mut bytes = 0u64;
    // Cargo renames and unlinks temporary files and directories during builds.
    walk(root, room, true, &mut |path, meta| {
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
    let created = meta.created().ok().map_or(0, nanos);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((meta.dev(), meta.ino(), created))
    }
    #[cfg(not(unix))]
    Ok((0, 0, created))
}

fn now() -> u64 {
    nanos(SystemTime::now())
}

fn nanos(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |at| at.as_nanos() as u64)
}

#[cfg(test)]
#[path = "cargo_size_tests.rs"]
mod tests;
