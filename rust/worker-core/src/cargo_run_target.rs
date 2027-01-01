//! One warm cargo target per native writer run, kept under the pool root of the host's build
//! target as `run-<id>`. A run never waits for a pool slot: it takes its own target, seeded
//! from an idle slot's compiled dependencies when one exists and cold otherwise. A resumed run
//! finds its target again by its id. The target goes with the run: removed when the run
//! completes, swept when the run is long dead, never while a lock on it is held.
use crate::{
    cargo_cache::{try_exclusive_lease, try_shared_lease},
    cargo_pool::{self, SlotLease},
    cargo_pool_trim::{remove_guarded_if, slot_entry, slot_size},
    disk_hygiene::{scan_children_until, Report},
};
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

#[cfg(target_os = "linux")]
#[path = "cargo_writer_slot.rs"]
mod writer_slot;
#[cfg(target_os = "linux")]
pub(crate) use writer_slot::bound_owner;
#[cfg(target_os = "linux")]
pub use writer_slot::WriterSlot;

/// Directory-name prefix of a run's target in the pool root.
pub const RUN_PREFIX: &str = "run-";

/// Whether this directory name identifies a writer target instead of a pool slot.
pub(crate) fn is_run_target_name(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name.starts_with(RUN_PREFIX) && !name.contains('.'))
}
/// Stamp file, touched when a run takes its target; its age is the age of the target.
const STAMP: &str = ".pg-run-used";

/// Recognize a target marked by the per-run Cargo pool.
pub fn is_managed_run_target(dir: &Path) -> bool {
    dir.file_name().is_some_and(is_run_target_name) && dir.join(STAMP).is_file()
}

const SEED_PREFIX: &str = ".seed-";
const SEED_SUFFIX: &str = ".tmp";
/// A target whose run record is gone is swept after this idle time.
const MISSING_GRACE: Duration = Duration::from_secs(3600);
/// A target of a terminal run (failed, stopped: resumable) is swept after this idle time.
const TERMINAL_GRACE: Duration = Duration::from_secs(24 * 3600);
/// Limit the logical artifact bytes replicated by any single seed.
const MAX_SEED_BYTES: u64 = 4 << 30;

/// The target directory of `run_id`: the id itself when it already starts with `run-`.
pub fn run_target_path(primary: &Path, run_id: &str) -> io::Result<PathBuf> {
    let safe: String = run_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        return Err(io::Error::other("run id is empty"));
    }
    let name = if safe.starts_with(RUN_PREFIX) {
        safe
    } else {
        format!("{RUN_PREFIX}{safe}")
    };
    Ok(cargo_pool::pool_root(primary)?.join(name))
}

/// The run targets present in the pool root (real directories only).
pub fn run_targets(primary: &Path) -> Vec<PathBuf> {
    let Ok(root) = cargo_pool::pool_root(primary) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            is_run_target_name(&entry.file_name()) && entry.file_type().is_ok_and(|t| t.is_dir())
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// Take the target of `run_id`: its existing one (a resume), a copy of an idle slot's compiled
/// dependencies, or an empty one. `copy_budget` is the number of bytes the disk can spare for a
/// seed copy; a seed larger than that is skipped. Fails at once when another process holds the
/// target.
pub fn acquire_run_target(primary: &Path, run_id: &str, copy_budget: u64) -> io::Result<SlotLease> {
    let dir = run_target_path(primary, run_id)?;
    let root = dir.parent().expect("run target has a parent");
    acquire_at(primary, root, &dir, run_id, copy_budget)
}

/// Take a writer's target using the admitted canonical pool and target paths.
pub fn acquire_at(
    primary: &Path,
    root: &Path,
    dir: &Path,
    run_id: &str,
    copy_budget: u64,
) -> io::Result<SlotLease> {
    match fs::symlink_metadata(root) {
        Ok(meta) if !meta.is_dir() => return Err(io::Error::other("pool root is not a directory")),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir_all(root)?,
        Err(e) => return Err(e),
    }
    let lock = try_exclusive_lease(dir)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "the run's cargo target is held by another process",
        )
    })?;
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(io::Error::other("run cargo target is not a directory")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if dir.parent() != Some(root) {
                return Err(io::Error::other("relocated run target disappeared"));
            }
            if !adopt(primary, dir) && !seed(primary, dir, copy_budget) {
                crate::run::record_io::create_private_dir(dir)?;
            }
        }
        Err(e) => return Err(e),
    }
    fs::write(dir.join(STAMP), b"")?;
    cargo_pool::run_lease(primary, Some(root), dir, run_id, lock)
}

/// Mark a run's target as used now, so the sweep measures its idle time from this moment.
/// A target that does not exist is left alone.
pub fn touch_run_target(dir: &Path) {
    if dir.is_dir() {
        let _ = fs::write(dir.join(STAMP), b"");
    }
}

/// Cargo's own build locks of `target`, all taken without waiting; `None` when one is held.
#[cfg(unix)]
fn hold_cargo_locks(target: &Path) -> Option<Vec<crate::cargo_cache::ExclusiveLease>> {
    use crate::cargo_cache::CacheLease;
    let mut held = Vec::new();
    for profile in ["debug", "release"] {
        let Ok(entries) = fs::read_dir(target.join(profile)) else {
            continue;
        };
        for entry in entries.flatten() {
            if !is_cargo_build_lock(&entry.file_name()) {
                continue;
            }
            let file = fs::File::open(entry.path()).ok()?;
            held.push(CacheLease::try_exclusive_file(file).ok()??);
        }
    }
    Some(held)
}

/// Whether a leaf is a Cargo build lock, including older Cargo versions' lock names.
#[cfg(unix)]
pub(crate) fn is_cargo_build_lock(name: &std::ffi::OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b".cargo") && name.ends_with(b"lock")
}

/// Refuse operations requiring Cargo's locks where the target pool has no lease support.
#[cfg(not(unix))]
fn hold_cargo_locks(_: &Path) -> Option<Vec<crate::cargo_cache::ExclusiveLease>> {
    None
}

/// Take an idle pool slot itself: it leaves the pool under the run's name, no byte is copied.
/// The slot's lease and Cargo's own build locks must be free.
fn adopt(primary: &Path, dir: &Path) -> bool {
    adopt_with(primary, dir, |_| ())
}

/// As `adopt`; `held` sees the slot's old path after its receipt is gone while the lease is held.
fn adopt_with(primary: &Path, dir: &Path, held: impl FnOnce(&Path)) -> bool {
    for slot in cargo_pool::existing_pool_slots(primary) {
        // `slot-1` is the warm slot owned fast checks reserve: a two-slot host keeps it.
        if slot == primary
            || slot.is_symlink()
            || cargo_pool::is_review_slot(&slot)
            || slot.ends_with("slot-1")
        {
            continue;
        }
        let Ok(Some(lease)) = try_exclusive_lease(&slot) else {
            continue;
        };
        let Some(_cargo_locks) = hold_cargo_locks(&slot) else {
            continue;
        };
        if fs::rename(&slot, dir).is_ok() {
            // The receipt goes while the lease is still held: a fast check that recreates the
            // numbered slot after the release publishes a receipt of its own, which stays.
            if let Ok(lock) = cargo_pool::lease_file_path(&slot) {
                let _ = fs::remove_file(lock);
            }
            held(&slot);
            drop(lease);
            return true;
        }
    }
    false
}

/// Clone the compiled dependencies of an idle slot to `dir` and publish them by one rename.
/// Skipped at once where the filesystem cannot clone files.
/// The primary is pinned with a shared lease so a concurrent spawn can still take its lease.
/// Cargo's own output locks exclude builds while the snapshot is measured and copied.
fn seed(primary: &Path, dir: &Path, budget: u64) -> bool {
    let mut sources: Vec<(SystemTime, PathBuf)> = cargo_pool::existing_pool_slots(primary)
        .into_iter()
        .filter(|slot| !cargo_pool::is_review_slot(slot))
        .filter_map(|slot| {
            let modified = fs::metadata(slot.join("debug")).ok()?.modified().ok()?;
            Some((modified, slot))
        })
        .collect();
    sources.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    let Some(root) = dir.parent() else {
        return false;
    };
    for (_, source) in sources {
        let lease = if source == primary {
            try_shared_lease(&source)
        } else {
            try_exclusive_lease(&source)
        };
        let Ok(Some(_lease)) = lease else {
            continue;
        };
        let Some(_cargo_locks) = hold_cargo_locks(&source) else {
            continue;
        };
        let mut left = budget.min(MAX_SEED_BYTES);
        let mut within_budget = |bytes: u64| {
            let Some(remaining) = left.checked_sub(bytes) else {
                return false;
            };
            left = remaining;
            true
        };
        if scan_children_until(&source, &mut within_budget, slot_entry).is_err() {
            continue;
        }
        let Ok(entries) = seed_entries(&source) else {
            continue;
        };
        let Ok(scratch) = crate::run::record_io::private_temp_dir(root, SEED_PREFIX, SEED_SUFFIX)
        else {
            continue;
        };
        let Ok(Some(copy_lease)) = try_exclusive_lease(scratch.path()) else {
            continue;
        };
        // Only a filesystem that clones files makes a copy cheap; otherwise the run starts empty.
        let copied = Command::new("cp")
            .args(["-a", "--reflink=always", "--"])
            .args(&entries)
            .arg(scratch.path())
            .status()
            .is_ok_and(|s| s.success());
        let installed = copied && fs::rename(scratch.path(), dir).is_ok();
        let lock = cargo_pool::lease_file_path(scratch.path());
        drop(copy_lease);
        if let Ok(lock) = lock {
            let _ = fs::remove_file(lock);
        }
        if installed {
            let _ = scratch.keep();
            return true;
        }
    }
    false
}

/// Find interrupted seed directories, including the older PID-named scratch directories.
fn seed_scratch_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.strip_prefix(SEED_PREFIX)?.strip_suffix(SEED_SUFFIX))
                    .is_some_and(|name| {
                        !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    })
        })
        .map(|entry| entry.path())
        .collect()
}

/// List the reusable contents of the slot while its lease is held.
fn seed_entries(source: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if slot_entry(&entry)? {
            paths.push(entry.path());
        }
    }
    Ok(paths)
}

/// Remove a private run target while its lease still excludes a concurrent resume.
pub fn reclaim_run_target(lease: SlotLease) -> io::Result<bool> {
    reclaim_run_target_for(lease, None, None)
}

/// Reclaim a terminal target while keeping the owning repository and run state available.
pub fn reclaim_run_target_for(
    lease: SlotLease,
    repo: Option<&Path>,
    state: Option<&Path>,
) -> io::Result<bool> {
    let root = lease
        .run_pool
        .as_deref()
        .ok_or_else(|| io::Error::other("lease is not for a private run target"))?;
    let path = &lease.path;
    let name = path.file_name().filter(|name| is_run_target_name(name));
    let Some(name) = name.and_then(|name| name.to_str()) else {
        return Err(io::Error::other("lease is not for a private run target"));
    };
    if path.parent() != Some(root) {
        return Err(io::Error::other(
            "relocated target lies outside its pool cleanup boundary",
        ));
    }
    let policy = crate::cleanup_policy::Policy::load()?;
    let default_state = crate::cleanup_policy::site_state()?;
    let state = state.unwrap_or(&default_state);
    let owner = crate::sweep_runs::target_run_ownership(state, name, None, &policy)?;
    if owner.protected {
        return Err(crate::cleanup_policy::protected());
    }
    remove_idle_target(
        root,
        path,
        true,
        (
            repo.or(owner.repo.as_deref()),
            Some(state),
            "terminal-run-cargo-target",
        ),
    )
}

/// Recheck process references before taking Cargo locks and hold them through removal.
fn remove_idle_target(
    root: &Path,
    path: &Path,
    apply: bool,
    journal: (Option<&Path>, Option<&Path>, &str),
) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    let checkout = writer_slot::bound_checkout(path)?;
    #[cfg(target_os = "linux")]
    let journal = (checkout.as_deref().or(journal.0), journal.1, journal.2);
    let mut cargo_locks = None;
    remove_guarded_if(root, path, apply, journal, |target| {
        if !crate::cargo_pool_trim::target_has_no_references(target) {
            return false;
        }
        // Inspect references before our own Cargo lock descriptors enter the target.
        cargo_locks = hold_cargo_locks(target);
        cargo_locks.is_some()
    })
}

#[path = "cargo_run_target_sweep.rs"]
mod sweep;
#[cfg(target_os = "linux")]
pub(crate) use sweep::sweep_run_targets_under_pressure;
pub use sweep::{sweep_at_for_tests, sweep_run_targets, trim_run_targets};

#[cfg(test)]
#[path = "cargo_run_target_adopt_tests.rs"]
mod adopt_tests;
