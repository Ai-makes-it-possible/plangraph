//! Shared cache state that no build can use goes while builds keep running.
//!
//! A running build or a held cache lease keeps the whole cache out of the ordinary trim. Builds
//! that follow each other without a gap then never let it run, and the cache grows until the
//! build hold closes. This pass takes only what a build cannot have in use: incremental
//! sessions, build variants and policy binaries untouched for [`UNUSED_AFTER`] that no process
//! references. Under a lease another build holds, an entry also needs its compiler session
//! locks, which must be free to take.
use super::{remove_cache_entry, Guards, Report};
#[cfg(target_os = "linux")]
use std::fs;
use std::{io, path::Path};

/// Trim the unused state of `cache` down to `cap` (everything unused when `pressure`).
pub(super) fn trim_unused(
    cache: &Path,
    guards: &Guards,
    cap: u64,
    pressure: bool,
    apply: bool,
    report: &mut Report,
) -> io::Result<()> {
    trim_unused_with(cache, guards, cap, pressure, apply, false, &mut |_| {}, report)
}

/// As [`trim_unused`]; `identified` refuses a target without Cargo's own markers and
/// `before_remove` runs just before an entry is rechecked and removed.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
pub(super) fn trim_unused_with(
    cache: &Path,
    guards: &Guards,
    cap: u64,
    pressure: bool,
    apply: bool,
    _identified: bool,
    before_remove: &mut dyn FnMut(&Path),
    report: &mut Report,
) -> io::Result<()> {
    use crate::shared_target::{candidates_older, policy_bins, UNUSED_AFTER};
    let meta = match fs::symlink_metadata(cache) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() || meta.file_type().is_symlink() || !crate::private_targets::owned(cache)? {
        return Ok(());
    }
    let canonical = cache.canonicalize()?;
    if guards.protects(cache) || guards.protects(&canonical) || canonical.join(".git").exists() {
        return Ok(());
    }
    // Our own exclusive lease proves no build runs; a lease held by a build or a trim does not.
    let (_lease, own) = match crate::cargo_cache::try_exclusive_lease(cache)? {
        Some(lease) => (Some(lease), true),
        None => (None, false),
    };
    let bytes = crate::cargo_pool_trim::pool_slot_size(&canonical)?;
    if !pressure && bytes <= cap {
        return Ok(());
    }
    let now = std::time::SystemTime::now();
    let mut found = candidates_older(&canonical, now, UNUSED_AFTER, || true)?;
    found.extend(policy_bins(&canonical, now, UNUSED_AFTER)?);
    let mut bytes = bytes;
    for (candidate, size) in found {
        if !pressure && bytes <= cap {
            break;
        }
        if guards.protects(&candidate) || (!apply && report.projected.covers(&candidate)) {
            continue;
        }
        if !crate::cargo_pool_trim::target_has_no_references(&candidate) {
            report.skipped.push(format!(
                "{}: active build or process reference",
                candidate.display()
            ));
            continue;
        }
        // A foreign lease needs the compiler's own proof: every session lock is free.
        let Some(_locks) = (own || candidate.starts_with(canonical.join("policy-bin")))
            .then(Vec::new)
            .or_else(|| session_locks(&candidate))
        else {
            continue;
        };
        before_remove(&candidate);
        if let Some(credit) = remove_cache_entry(&canonical, &candidate, size, apply, report) {
            bytes = bytes.saturating_sub(credit);
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
pub(super) fn trim_unused_with(
    _: &Path,
    _: &Guards,
    _: u64,
    _: bool,
    _: bool,
    _: bool,
    _: &mut dyn FnMut(&Path),
    _: &mut Report,
) -> io::Result<()> {
    Ok(())
}

/// Every `*.lock` file below `dir` (two levels), taken exclusively; `None` when there is none
/// or one is held, so a session that is in use is never taken.
#[cfg(target_os = "linux")]
fn session_locks(dir: &Path) -> Option<Vec<fs::File>> {
    use std::os::fd::AsRawFd;
    let mut locks = vec![];
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..2 {
        let mut next = vec![];
        for parent in level {
            for entry in fs::read_dir(&parent).ok()? {
                let entry = entry.ok()?;
                let kind = entry.file_type().ok()?;
                if kind.is_dir() {
                    next.push(entry.path());
                } else if kind.is_file() && entry.path().extension().is_some_and(|e| e == "lock") {
                    let file = fs::File::open(entry.path()).ok()?;
                    // SAFETY: the file owns the descriptor.
                    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
                    {
                        return None;
                    }
                    locks.push(file);
                }
            }
        }
        level = next;
    }
    (!locks.is_empty()).then_some(locks)
}
