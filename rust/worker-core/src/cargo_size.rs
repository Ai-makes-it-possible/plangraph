//! The size of a Cargo target: a walk on a thread given up at the limit, else the stored reading.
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

/// The longest a caller waits for a reading, far inside the 180 s admission window.
pub const LIMIT: Duration = Duration::from_secs(10);
/// A walk at least this long is answered from the stored measurement.
const SLOW_WALK_MS: u64 = 2_000;
/// Age at which a slow target is walked again in the background.
const REFRESH_AFTER_SECS: u64 = 600;
/// A quick walk rewrites a record only once it is this old.
const REWRITE_AFTER_SECS: u64 = 60;
/// The recorder outwaits a caller that was given up at [`LIMIT`] and still holds the lock.
const RECORDER_WAIT: Duration = Duration::from_secs(11);
const LOCK_POLL: Duration = Duration::from_millis(20);

/// One finished walk, stored beside its target as `<name>.plangraph-size.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Measurement {
    path: PathBuf,
    /// Device, inode and creation time: a replaced directory has no measurement.
    identity: (u64, u64, u64),
    bytes: u64,
    measured_at: u64,
    walk_ms: u64,
}

/// What the reading thread reports to the caller that may give it up.
enum Step {
    Target(PathBuf),
    /// A stored reading that answers if the walk does not end.
    Stored(u64),
    Unstorable(io::Error),
    /// The bytes, and whether the record is due for a walk in the background.
    Answer(io::Result<(u64, bool)>),
}

/// Allocated bytes of `target` within `limit`, whatever the file system does; a missing one holds
/// none. While the target is leased exclusively, as for a trim or a deletion, only a walk finished
/// now answers. `refresh` must start [`record`] outside the caller's wait.
pub fn size(target: &Path, limit: Duration, refresh: impl FnOnce(&Path)) -> io::Result<u64> {
    size_with(target, limit, allocated_bytes, refresh)
}

fn size_with(
    target: &Path,
    limit: Duration,
    walk: impl FnOnce(&Path) -> io::Result<u64> + Send + 'static,
    refresh: impl FnOnce(&Path),
) -> io::Result<u64> {
    let end = Instant::now() + limit;
    let (report, steps) = mpsc::channel();
    let mut found = target.to_path_buf();
    let path = found.clone();
    thread::Builder::new()
        .name("cargo-size".into())
        .spawn(move || {
            let answer = read(&path, walk, &report);
            let _ = report.send(Step::Answer(answer));
        })?;
    let (mut stored, mut unstorable) = (None, None);
    loop {
        match steps.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Step::Target(path)) => found = path,
            Ok(Step::Stored(bytes)) => stored = Some(bytes),
            Ok(Step::Unstorable(error)) => unstorable = Some(error),
            Ok(Step::Answer(answer)) => {
                let (bytes, due) = answer?;
                if due {
                    refresh(&found);
                }
                return Ok(bytes);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("cargo size reading failed"));
            }
        }
    }
    refresh(&found);
    stored.ok_or_else(|| {
        let mut message = format!(
            "cargo target size of {} is not measured yet; a background measurement is running",
            found.display()
        );
        if let Some(error) = unstorable {
            message.push_str(&format!("; the measurement cannot be stored: {error}"));
        }
        io::Error::new(io::ErrorKind::TimedOut, message)
    })
}

/// One reading; every file system call of [`size`] is made here.
fn read(
    target: &Path,
    walk: impl FnOnce(&Path) -> io::Result<u64>,
    report: &mpsc::Sender<Step>,
) -> io::Result<(u64, bool)> {
    let target = match target.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((0, false)),
        Err(error) => return Err(error),
    };
    let _ = report.send(Step::Target(target.clone()));
    let identity = identity(&target)?;
    // Trims and deletions hold this lease exclusively, and no stored reading may decide them.
    let deciding_removal = crate::cargo_cache::try_shared_lease(&target)?.is_none();
    let lock = sibling(&target, ".plangraph-size")?;
    let (_walking, row) = loop {
        let row = load(&target).filter(|row| row.identity == identity);
        let usable = row.as_ref().filter(|_| !deciding_removal);
        if let Some(row) = usable.filter(|row| row.walk_ms >= SLOW_WALK_MS) {
            return Ok((row.bytes, age(row) >= REFRESH_AFTER_SECS));
        }
        if let Some(walking) = crate::cargo_cache::try_exclusive_lease(&lock)? {
            break (walking, row);
        }
        // One walk per target: a stored reading answers while another one runs.
        if let Some(row) = usable {
            return Ok((row.bytes, false));
        }
        thread::sleep(LOCK_POLL);
    };
    match &row {
        Some(row) if !deciding_removal => {
            let _ = report.send(Step::Stored(row.bytes));
        }
        Some(_) => {}
        // A record that cannot be written would leave every later start without one.
        None => {
            if let Err(error) = write(&target, b"{}") {
                let _ = report.send(Step::Unstorable(error));
            }
        }
    }
    let started = Instant::now();
    let bytes = walk(&target)?;
    let walk_ms = millis(started.elapsed());
    if deciding_removal
        || walk_ms >= SLOW_WALK_MS
        || row.is_none_or(|row| age(&row) >= REWRITE_AFTER_SECS)
    {
        let row = Measurement {
            path: target,
            identity,
            bytes,
            measured_at: now(),
            walk_ms,
        };
        if let Err(error) = store(&row) {
            eprintln!("cargo size of {} not stored: {error}", row.path.display());
        }
    }
    Ok((bytes, false))
}

/// Walk `target` to the end and store the result; a walk already running is left to finish.
pub fn record(target: &Path) -> io::Result<()> {
    record_waiting(target, RECORDER_WAIT)
}

fn record_waiting(target: &Path, wait: Duration) -> io::Result<()> {
    let (called, end) = (now(), Instant::now() + wait);
    let target = target.canonicalize()?;
    let lock = sibling(&target, ".plangraph-size")?;
    let _walking = loop {
        if let Some(walking) = crate::cargo_cache::try_exclusive_lease(&lock)? {
            break walking;
        }
        if Instant::now() >= end {
            return Ok(());
        }
        thread::sleep(LOCK_POLL);
    };
    let identity = identity(&target)?;
    // Another walk stored this target while this one waited.
    if load(&target).is_some_and(|row| row.identity == identity && row.measured_at > called) {
        return Ok(());
    }
    let started = Instant::now();
    let bytes = allocated_bytes(&target)?;
    store(&Measurement {
        path: target,
        identity,
        bytes,
        measured_at: now(),
        walk_ms: millis(started.elapsed()),
    })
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
    if !measured {
        eprintln!("cargo size: the time limit of this run ended the measurement");
    }
}

/// Run `job` on a thread that is given up at `end`; `false` when it did not finish.
fn within(end: Instant, job: impl FnOnce() + Send + 'static) -> bool {
    let left = end.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return false;
    }
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        job();
        let _ = done.send(());
    });
    finished.recv_timeout(left).is_ok()
}

/// Record each primary target and the slots of its pool; one failure leaves the others measured.
pub fn record_pools(primaries: &[PathBuf]) {
    for primary in primaries {
        let slots = crate::cargo_pool::try_pool_slots(primary).unwrap_or_else(|error| {
            eprintln!("cargo size: pool of {}: {error}", primary.display());
            vec![primary.clone()]
        });
        for slot in slots.iter().filter(|slot| slot.is_dir()) {
            if let Err(error) = record_waiting(slot, Duration::ZERO) {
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

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "cargo_size_tests.rs"]
mod tests;
