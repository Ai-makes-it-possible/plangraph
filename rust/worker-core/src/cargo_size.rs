//! The size of a Cargo target for spawn admission: a bounded walk, else the stored measurement.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, UNIX_EPOCH},
};

/// A walk at least this long is answered from the stored measurement.
const SLOW_WALK_MS: u64 = 2_000;
/// The longest a caller waits for a walk, far inside the 180 s admission window.
const BUDGET: Duration = Duration::from_secs(10);
/// Age at which a slow target is walked again in the background.
const REFRESH_AFTER_SECS: u64 = 600;
/// A quick walk rewrites a record only once it is this old.
const REWRITE_AFTER_SECS: u64 = 60;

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

/// The caller's wait, overridable with `PLANGRAPH_CARGO_SIZE_BUDGET_MS`.
pub fn budget() -> Duration {
    std::env::var("PLANGRAPH_CARGO_SIZE_BUDGET_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(BUDGET, Duration::from_millis)
}

/// Allocated bytes of `target` without waiting longer than `budget`; a missing one holds none.
/// `refresh` must start [`record`] outside the caller's wait.
pub fn size(target: &Path, budget: Duration, refresh: impl FnOnce(&Path)) -> io::Result<u64> {
    let target = match target.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let identity = identity(&target)?;
    let stored = load(&target).filter(|row| row.identity == identity);
    if let Some(row) = stored.as_ref().filter(|row| row.walk_ms >= SLOW_WALK_MS) {
        if now().saturating_sub(row.measured_at) >= REFRESH_AFTER_SECS {
            refresh(&target);
        }
        return Ok(row.bytes);
    }
    let started = Instant::now();
    match allocated_bytes(&target, Some(started + budget)) {
        Ok(bytes) => {
            let walk_ms = millis(started.elapsed());
            if walk_ms >= SLOW_WALK_MS
                || stored
                    .is_none_or(|row| now().saturating_sub(row.measured_at) >= REWRITE_AFTER_SECS)
            {
                store(&Measurement {
                    path: target,
                    identity,
                    bytes,
                    measured_at: now(),
                    walk_ms,
                });
            }
            Ok(bytes)
        }
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            refresh(&target);
            let Some(mut row) = stored else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "cargo target size of {} is not measured yet; \
                         a background measurement is running",
                        target.display()
                    ),
                ));
            };
            // Later callers answer at once instead of spending the budget again.
            row.walk_ms = SLOW_WALK_MS;
            store(&row);
            Ok(row.bytes)
        }
        Err(error) => Err(error),
    }
}

/// Walk `target` to the end and store the result; a walk already running is left to finish.
pub fn record(target: &Path) -> io::Result<()> {
    let target = target.canonicalize()?;
    let lock = sibling(&target, ".plangraph-size")?;
    let Some(_walking) = crate::cargo_cache::try_exclusive_lease(&lock)? else {
        return Ok(());
    };
    let identity = identity(&target)?;
    let started = Instant::now();
    let bytes = allocated_bytes(&target, None)?;
    store(&Measurement {
        path: target,
        identity,
        bytes,
        measured_at: now(),
        walk_ms: millis(started.elapsed()),
    });
    Ok(())
}

/// Store the size of every shared Cargo target and pool slot; the scheduled hygiene run calls it.
pub fn record_shared() {
    let mut primaries = crate::cargo_cache::shared_cache_roots().unwrap_or_else(|error| {
        eprintln!("cargo size: shared cache roots unavailable: {error}");
        Vec::new()
    });
    let mounted = crate::cargo_build_target::inventory().0;
    primaries.extend(mounted.into_iter().map(|row| row.primary));
    record_pools(&primaries);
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

/// Allocated file bytes under `root`, each inode once, links not followed; `TimedOut` past `end`.
fn allocated_bytes(root: &Path, end: Option<Instant>) -> io::Result<u64> {
    let mut pending = vec![root.to_path_buf()];
    let mut seen = HashSet::new();
    let mut bytes = 0u64;
    while let Some(path) = pending.pop() {
        if end.is_some_and(|end| Instant::now() >= end) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // Cargo renames and unlinks temporary files during builds.
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if meta.is_dir() {
            match fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        pending.push(entry?.path());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        } else if !meta.is_symlink() {
            bytes = bytes.saturating_add(file_bytes(&meta, &mut seen));
        }
    }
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

/// Keep `row` beside its target. A failed write costs only the next walk, so it is reported.
fn store(row: &Measurement) {
    let written = sibling(&row.path, ".plangraph-size.json").and_then(|path| {
        let bytes = serde_json::to_vec(row)?;
        crate::run::record_io::atomic_write_private_in_existing_dir(&path, &bytes)
    });
    if let Err(error) = written {
        eprintln!("cargo size of {} not stored: {error}", row.path.display());
    }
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
