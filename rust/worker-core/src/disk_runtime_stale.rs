//! Shared cache state that no build can use goes while builds keep running.
//!
//! A running build or a held cache lease keeps the whole cache out of the ordinary trim. Builds
//! that follow each other without a gap then never let it run, and the cache grows until the
//! build hold closes. This pass takes only what a build cannot have in use: incremental
//! sessions, build variants untouched for [`UNUSED_AFTER`], and policy binaries and CLI test builds
//! untouched for [`COPY_UNUSED_AFTER`], that no process
//! references, checked again just before each removal. Under a lease another build holds, an
//! entry also needs compiler session locks that are all free to take, and a built copy,
//! which has none, stays. A target without Cargo's own markers is left alone when the caller
//! requires an identified target, and a folder that cannot be read ends the pass with a note.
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
    trim_unused_with(
        cache,
        guards,
        cap,
        pressure,
        apply,
        false,
        &mut |_| {},
        report,
    )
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
    identified: bool,
    before_remove: &mut dyn FnMut(&Path),
    report: &mut Report,
) -> io::Result<()> {
    use crate::cargo_pool_trim::note_incomplete;
    use crate::shared_target::{
        candidates_older, cli_test_builds, policy_bins, COPY_UNUSED_AFTER, UNUSED_AFTER,
    };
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
    if identified && !crate::shared_target::cargo_output(&canonical) {
        report.skipped.push(format!(
            "{}: not an identified Cargo target",
            canonical.display()
        ));
        return Ok(());
    }
    // Our own exclusive lease proves no build runs; a lease held by a build or a trim does not.
    let (_lease, own) = match crate::cargo_cache::try_exclusive_lease(cache)? {
        Some(lease) => (Some(lease), true),
        None => (None, false),
    };
    let mut bytes = match crate::cargo_pool_trim::pool_slot_size(&canonical) {
        Ok(bytes) => bytes,
        Err(e) => {
            note_incomplete(report, &canonical, &e);
            return Ok(());
        }
    };
    if !pressure && bytes <= cap {
        return Ok(());
    }
    let now = std::time::SystemTime::now();
    let found = candidates_older(&canonical, now, UNUSED_AFTER, || true).and_then(|mut found| {
        found.extend(policy_bins(&canonical, now, COPY_UNUSED_AFTER)?);
        found.extend(cli_test_builds(&canonical, now, COPY_UNUSED_AFTER)?);
        Ok(found)
    });
    let found = match found {
        Ok(found) => found,
        Err(e) => {
            note_incomplete(report, &canonical, &e);
            return Ok(());
        }
    };
    let copies = [canonical.join("policy-bin"), canonical.join("cli-tests")];
    let is_copy = |path: &Path| copies.iter().any(|copies| path.starts_with(copies));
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
        if !own && is_copy(&candidate) {
            report.skipped.push(format!(
                "{}: built copy under a lease another build holds",
                candidate.display()
            ));
            continue;
        }
        before_remove(&candidate);
        // A build may have taken the entry since the scan: look again.
        match crate::disk_hygiene::scan_until(&candidate, &mut |_| true) {
            Ok((_, newest))
                if now_unused(
                    newest,
                    if is_copy(&candidate) {
                        COPY_UNUSED_AFTER
                    } else {
                        UNUSED_AFTER
                    },
                ) => {}
            Ok(_) => {
                report
                    .skipped
                    .push(format!("{}: touched since the scan", candidate.display()));
                continue;
            }
            Err(e) => {
                note_incomplete(report, &candidate, &e);
                continue;
            }
        }
        if !crate::cargo_pool_trim::target_has_no_references(&candidate) {
            report.skipped.push(format!(
                "{}: active build or process reference",
                candidate.display()
            ));
            continue;
        }
        // A foreign lease needs the compiler's own proof: every session lock is free. The locks
        // stay held, so no session starts on the entry, until it is gone.
        let _locks = if own {
            vec![]
        } else {
            match session_locks(&candidate) {
                Ok(locks) => locks,
                Err(reason) => {
                    report
                        .skipped
                        .push(format!("{}: {reason}", candidate.display()));
                    continue;
                }
            }
        };
        if let Some(credit) = remove_cache_entry(&canonical, &candidate, size, apply, report) {
            bytes = bytes.saturating_sub(credit);
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn now_unused(newest: std::time::SystemTime, age: std::time::Duration) -> bool {
    std::time::SystemTime::now()
        .duration_since(newest)
        .unwrap_or_default()
        > age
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

/// Folder levels searched for session locks; Cargo keeps them within a few levels.
#[cfg(target_os = "linux")]
const LOCK_DEPTH: usize = 6;

/// Every `*.lock` file below `dir`, taken exclusively. The reason when there is none or one is
/// held or unreadable, so a session that is in use is never taken.
#[cfg(target_os = "linux")]
fn session_locks(dir: &Path) -> Result<Vec<fs::File>, &'static str> {
    use std::os::fd::AsRawFd;
    const UNREADABLE: &str = "session locks unreadable";
    let mut locks = vec![];
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..LOCK_DEPTH {
        let mut next = vec![];
        for parent in level {
            for entry in fs::read_dir(&parent).map_err(|_| UNREADABLE)? {
                let entry = entry.map_err(|_| UNREADABLE)?;
                let kind = entry.file_type().map_err(|_| UNREADABLE)?;
                if kind.is_dir() {
                    next.push(entry.path());
                } else if kind.is_file() && entry.path().extension().is_some_and(|e| e == "lock") {
                    let file = fs::File::open(entry.path()).map_err(|_| UNREADABLE)?;
                    // SAFETY: the file owns the descriptor.
                    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
                    {
                        return Err("session lock held");
                    }
                    locks.push(file);
                }
            }
        }
        level = next;
    }
    if locks.is_empty() {
        return Err("no session lock to prove it is free");
    }
    Ok(locks)
}
