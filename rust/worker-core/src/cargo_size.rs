//! The size of a Cargo target: the stored measurement, or for a trim or deletion a walk made now.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

/// The longest a trim or a deletion waits for its walk.
pub const LIMIT: Duration = Duration::from_secs(10);
/// A stored measurement older than this still answers and is walked again in the background.
const REFRESH_AFTER_SECS: u64 = 600;
const LOCK_POLL: Duration = Duration::from_millis(20);

/// One finished walk, stored beside its target as `<name>.plangraph-size.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Measurement {
    path: PathBuf,
    /// Device, inode and creation time: a replaced directory has no measurement.
    identity: (u64, u64, u64),
    bytes: u64,
    measured_at: u64,
}

/// Allocated bytes, and for a stored measurement its age in seconds.
pub type Reading = (u64, Option<u64>);

/// The size of `target`; a missing one holds none.
///
/// The stored measurement answers without a walk. `refresh` must start [`record`] in another
/// process; it is called when the value is missing or old and no walk is running. While the target
/// is leased exclusively, as for a trim or a deletion, only a walk finished within `limit` answers.
pub fn size(target: &Path, limit: Duration, refresh: impl FnOnce(&Path)) -> io::Result<Reading> {
    size_with(target, limit, allocated_bytes, refresh)
}

fn size_with(
    target: &Path,
    limit: Duration,
    walk: impl FnOnce(&Path) -> io::Result<u64> + Send + 'static,
    refresh: impl FnOnce(&Path),
) -> io::Result<Reading> {
    let target = match target.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((0, None)),
        Err(error) => return Err(error),
    };
    // Trims and deletions hold the target's lease exclusively. Holding it shared while the
    // record is read keeps one from starting between the check and the value.
    let Some(_shared) = crate::cargo_cache::try_shared_lease(&target)? else {
        return walk_within(target, limit, walk).map(|bytes| (bytes, None));
    };
    stored_reading(&target, refresh)
}

fn stored_reading(target: &Path, refresh: impl FnOnce(&Path)) -> io::Result<Reading> {
    let identity = identity(target)?;
    let current = || load(target).filter(|row| row.identity == identity);
    let lock = sibling(target, ".plangraph-size")?;
    if let Some(row) = current() {
        let age = age(&row);
        // A held lock is a walk that will replace the value.
        if age > REFRESH_AFTER_SECS
            && !matches!(crate::cargo_cache::try_exclusive_lease(&lock), Ok(None))
        {
            refresh(target);
        }
        return Ok((row.bytes, Some(age)));
    }
    let shown = target.display();
    // "No record" is decided with the measurement lock held: no walk can publish meanwhile.
    if let Some(walking) = crate::cargo_cache::try_exclusive_lease(&lock)? {
        if let Some(row) = current() {
            return Ok((row.bytes, Some(age(&row))));
        }
        // A record that cannot be written would leave every later start without one.
        write(target, b"{}").map_err(|error| {
            let message = format!(
                "cargo target size of {shown} cannot be measured: the measurement cannot be stored: {error}"
            );
            io::Error::new(error.kind(), message)
        })?;
        drop(walking);
        refresh(target);
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        format!(
            "cargo target size of {shown} is not measured yet; a background measurement is running"
        ),
    ))
}

/// A walk made now, on a thread given up at `limit`, whatever the file system does.
fn walk_within(
    target: PathBuf,
    limit: Duration,
    walk: impl FnOnce(&Path) -> io::Result<u64> + Send + 'static,
) -> io::Result<u64> {
    let end = Instant::now() + limit;
    let (done, answer) = mpsc::channel();
    let walked = target.clone();
    thread::Builder::new()
        .name("cargo-size".into())
        .spawn(move || {
            let _ = done.send(measure(&walked, end, walk));
        })?;
    match answer.recv_timeout(limit) {
        Ok(Ok(Some((bytes, stored)))) => {
            if let Err(error) = stored {
                eprintln!("cargo size of {} not stored: {error}", target.display());
            }
            Ok(bytes)
        }
        Ok(Err(error)) => Err(io::Error::new(
            error.kind(),
            format!("{error}; nothing is deleted"),
        )),
        Ok(Ok(None)) | Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "cargo target size of {} has no reading made now; nothing is deleted",
                target.display()
            ),
        )),
    }
}

/// Walk `target` under the measurement lock and store the result: the bytes and whether storing
/// worked, or `None` when another walk kept the lock until `end`.
fn measure(
    target: &Path,
    end: Instant,
    walk: impl FnOnce(&Path) -> io::Result<u64>,
) -> io::Result<Option<(u64, io::Result<()>)>> {
    let lock = sibling(target, ".plangraph-size")?;
    let _walking = loop {
        if let Some(walking) = crate::cargo_cache::try_exclusive_lease(&lock)? {
            break walking;
        }
        if Instant::now() >= end {
            return Ok(None);
        }
        thread::sleep(LOCK_POLL);
    };
    let identity = identity(target)?;
    let bytes = walk(target)?;
    let stored = store(&Measurement {
        path: target.to_path_buf(),
        identity,
        bytes,
        measured_at: now(),
    });
    Ok(Some((bytes, stored)))
}

/// Walk `target` to the end and store the result; a walk already running is left to finish.
pub fn record(target: &Path) -> io::Result<()> {
    let target = target.canonicalize()?;
    match measure(&target, Instant::now(), allocated_bytes)? {
        Some((_, stored)) => stored,
        None => Ok(()),
    }
}

/// Store the size of every shared Cargo target and pool slot, giving up at `end`; the scheduled
/// hygiene run calls it.
pub fn record_shared(end: Instant) {
    let measured = within(end, || {
        let mut primaries = crate::cargo_cache::shared_cache_roots().unwrap_or_else(|error| {
            eprintln!("cargo size: shared cache roots unavailable: {error}");
            Vec::new()
        });
        let mounted = crate::cargo_build_target::inventory().0;
        primaries.extend(mounted.into_iter().map(|row| row.primary));
        record_pools(&primaries);
    });
    match measured {
        Ok(true) => {}
        Ok(false) => eprintln!("cargo size: the time limit of this run ended the measurement"),
        Err(error) => eprintln!("cargo size: measurement not started: {error}"),
    }
}

/// Run `job` on a thread that is given up at `end`; `false` when it did not finish.
fn within(end: Instant, job: impl FnOnce() + Send + 'static) -> io::Result<bool> {
    let left = end.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Ok(false);
    }
    let (done, finished) = mpsc::channel();
    thread::Builder::new()
        .name("cargo-size-record".into())
        .spawn(move || {
            job();
            let _ = done.send(());
        })?;
    Ok(finished.recv_timeout(left).is_ok())
}

/// Record each primary target and the slots of its pool; one failure leaves the others measured.
pub fn record_pools(primaries: &[PathBuf]) {
    for primary in primaries {
        let slots = crate::cargo_pool::try_pool_slots(primary).unwrap_or_else(|error| {
            eprintln!("cargo size: pool of {}: {error}", primary.display());
            vec![primary.clone()]
        });
        for slot in slots.iter().filter(|slot| slot.is_dir()) {
            if let Err(error) = record(slot) {
                eprintln!("cargo size: {}: {error}", slot.display());
            }
        }
    }
}

/// Run this executable with `args` and `target`, detached from the caller's pipes and group.
pub fn spawn_detached(args: &[&str], target: &Path) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(args)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
        // An inherited pipe would hold the caller's read until the walk ends.
        for handle in [io::stdout().as_raw_handle(), io::stderr().as_raw_handle()] {
            // SAFETY: the handle belongs to this process; only its inherit flag changes.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
    command.spawn().map(drop)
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

/// `<parent>/<target name><suffix>`.
fn sibling(target: &Path, suffix: &str) -> io::Result<PathBuf> {
    let mut name = target
        .file_name()
        .ok_or_else(|| io::Error::other("cargo target needs a name"))?
        .to_os_string();
    name.push(suffix);
    Ok(target.with_file_name(name))
}

/// The record of `target`; an absent or unreadable one is no measurement.
fn load(target: &Path) -> Option<Measurement> {
    let path = sibling(target, ".plangraph-size.json").ok()?;
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Replace the record file of `target`.
fn write(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = sibling(target, ".plangraph-size.json")?;
    crate::run::record_io::atomic_write_private_in_existing_dir(&path, bytes)
}

fn store(row: &Measurement) -> io::Result<()> {
    write(&row.path, &serde_json::to_vec(row)?)
}

fn age(row: &Measurement) -> u64 {
    now().saturating_sub(row.measured_at)
}

fn now() -> u64 {
    UNIX_EPOCH.elapsed().map_or(0, |at| at.as_secs())
}

#[cfg(test)]
#[path = "cargo_size_tests.rs"]
mod tests;
