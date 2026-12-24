//! Scheduled cleanup of terminal disposable clones and per-project storage accounting.

use super::{local_host, CopyState, Registry, WorkCopy};
use crate::{
    cleanup_policy,
    disk_hygiene::Report,
    work_disks::{self, CheckoutKind},
    workspace_launch::git_worktree_path,
};
use reap_proof::verify_disposable_until;
use reap_record::record_removals;
#[cfg(test)]
use reap_record::removal_unrecorded;
use serde::Serialize;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::Instant,
};

#[path = "reap_proof.rs"]
mod reap_proof;
#[path = "reap_record.rs"]
mod reap_record;

#[derive(Debug, Serialize)]
pub struct ProjectUsage {
    pub host: String,
    pub project: String,
    pub copies: u64,
    pub bytes: u64,
}

/// Return per-project usage for all registered hosts, including copies retained for inspection.
pub fn project_usage(rows: &[WorkCopy]) -> Vec<ProjectUsage> {
    let mut totals = BTreeMap::<_, (u64, u64)>::new();
    for row in rows.iter().filter(|row| row.present) {
        let total = totals.entry((&row.host, &row.project)).or_default();
        total.0 += 1;
        total.1 = total.1.saturating_add(row.size_bytes);
    }
    totals
        .into_iter()
        .map(|((host, project), (copies, bytes))| ProjectUsage {
            host: host.clone(),
            project: project.clone(),
            copies,
            bytes,
        })
        .collect()
}

/// The checkouts the registry records for a run on this host.
pub fn run_checkouts() -> io::Result<Vec<PathBuf>> {
    let Some(mut registry) = super::Registry::configured()? else {
        return Ok(vec![]);
    };
    let copies = registry.local_copies(&super::local_host()?)?;
    Ok(copies
        .into_iter()
        .filter(|copy| copy.present && copy.run_id.is_some())
        .map(|copy| copy.path)
        .collect())
}

/// Reconcile the local drives and reclaim terminal clones within the hygiene budget.
pub fn reap_disposable(
    state: Option<&Path>,
    end: Instant,
    apply: bool,
    can_remove: impl Fn(&Path) -> io::Result<bool>,
    unlink: &dyn Fn() -> bool,
    mut reclaimed: impl FnMut(&Path, u64),
) -> io::Result<Report> {
    let empty = || Report {
        dry_run: !apply,
        ..Report::default()
    };
    let Some(mut registry) = Registry::configured()? else {
        return Ok(empty());
    };
    let host = local_host()?;
    if apply {
        record_removals(&mut registry, &host)?;
    }
    let roots: Vec<_> = work_disks::configured_roots()
        .filter_map(|root| root.canonicalize().ok())
        .map(|root| git_worktree_path(&root))
        .collect();
    if roots.is_empty() {
        return Ok(empty());
    }
    let mut rows = registry.local_copies(&host)?;
    // Both steps of the pass write the registry, one after the other.
    let ledger = RefCell::new(registry);
    let record_end = |path: &Path| {
        if apply {
            ledger.borrow_mut().observe(&host, path, CopyState::Ended)
        } else {
            Ok(())
        }
    };
    let remove = |row: &WorkCopy| {
        let bytes = ledger.borrow_mut().reap_ended(&host, &row.path, |fresh| {
            remove_disposable(fresh, &roots, state, end, &can_remove, unlink)?;
            Ok(fresh.size_bytes)
        })?;
        reclaimed(&row.path, bytes);
        Ok(bytes)
    };
    let mut report = pass(
        &mut rows,
        &roots,
        state,
        end,
        &can_remove,
        record_end,
        apply.then_some(remove),
    );
    for usage in project_usage(&if apply {
        ledger.borrow_mut().local_copies(&host)?
    } else {
        rows
    }) {
        report.actions.push(format!(
            "work-copy-usage {}",
            serde_json::to_string(&usage)?
        ));
    }
    Ok(report)
}

/// One pass over this computer's rows: end the reviewed copies, then remove what has ended.
fn pass(
    rows: &mut [WorkCopy],
    roots: &[PathBuf],
    state: Option<&Path>,
    end: Instant,
    can_remove: impl Fn(&Path) -> io::Result<bool>,
    record_end: impl FnMut(&Path) -> io::Result<()>,
    remove: Option<impl FnMut(&WorkCopy) -> io::Result<u64>>,
) -> Report {
    let unrecorded = end_reviewed(rows, state, end, record_end);
    let mut report = reap_candidates(rows, roots, end, can_remove, remove);
    report.skipped.extend(unrecorded);
    report
}

/// A review copy whose owner never closed it has ended once its run is over and its verdict is
/// stored. Return the copies whose end could not be recorded; those stay live.
fn end_reviewed(
    rows: &mut [WorkCopy],
    state: Option<&Path>,
    end: Instant,
    mut record_end: impl FnMut(&Path) -> io::Result<()>,
) -> Vec<String> {
    let Some(state) = state else {
        return Vec::new();
    };
    let mut skipped = Vec::new();
    for row in rows.iter_mut().filter(|row| {
        row.present && row.state == CopyState::Live && row.kind == CheckoutKind::Review
    }) {
        // The removal phase reports the used-up budget.
        if Instant::now() >= end {
            break;
        }
        if !verdict_stored(row, state) {
            continue;
        }
        match record_end(&row.path) {
            Ok(()) => row.state = CopyState::Ended,
            Err(error) => skipped.push(format!("{}: {error}", row.path.display())),
        }
    }
    skipped
}

/// Whether the run that names this checkout is over and has stored a pass or a fail for it. A fact
/// that cannot be read is not a verdict.
fn verdict_stored(row: &WorkCopy, state: &Path) -> bool {
    let read = || -> Option<bool> {
        let id = row.run_id.as_deref();
        let id = id.filter(|id| crate::run::record::valid_run_id(id))?;
        let path = state.join("runs").join(id).join("record.json");
        path.symlink_metadata().ok()?.is_file().then_some(())?;
        let record: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let named = Path::new(record["review_checkout"].as_str()?);
        Some(
            git_worktree_path(&named.canonicalize().ok()?) == row.path
                && crate::sweep_runs::finished(&record).ok()?
                && matches!(record["verdict"].as_str(), Some("pass" | "fail")),
        )
    };
    read() == Some(true)
}

/// Report planned removals or execute them through the locked registry operation.
fn reap_candidates(
    rows: &[WorkCopy],
    roots: &[PathBuf],
    end: Instant,
    can_remove: impl Fn(&Path) -> io::Result<bool>,
    mut remove: Option<impl FnMut(&WorkCopy) -> io::Result<u64>>,
) -> Report {
    let mut report = Report {
        dry_run: remove.is_none(),
        ..Report::default()
    };
    let mut order: Vec<_> = rows
        .iter()
        .filter(|row| row.present && row.kind != CheckoutKind::Runs)
        .collect();
    // Largest first: what the stage's time does not cover is the least to gain.
    order.sort_by_key(|row| std::cmp::Reverse(row.size_bytes));
    for (index, row) in order.iter().copied().enumerate() {
        if Instant::now() >= end {
            report
                .skipped
                .push("work-copy reaper budget exhausted".into());
            report.budget_exhausted = true;
            let ended = order[index..]
                .iter()
                .filter(|row| matches!(row.state, CopyState::Ended | CopyState::Merged));
            report
                .timed_out
                .extend(ended.map(|row| (row.path.clone(), Some(row.size_bytes))));
            break;
        }
        let result = verify_disposable_until(row, roots, Some(end)).and_then(|()| {
            if let Some(remove) = &mut remove {
                let bytes = remove(row)?;
                report.freed_bytes = report.freed_bytes.saturating_add(bytes);
                return Ok(bytes);
            }
            check_removal_evidence(&row.path, end, &can_remove)?;
            Ok(row.size_bytes)
        });
        match result {
            Ok(bytes) => {
                if report.dry_run {
                    report.projected.project(&row.path, bytes);
                }
                report.actions.push(format!(
                    "{} {} bytes={}",
                    if report.dry_run {
                        "would-remove"
                    } else {
                        "removed"
                    },
                    row.path.display(),
                    bytes,
                ));
            }
            Err(error) => report.skip_failed(&row.path, "", &error),
        }
    }
    report
}

/// [`verify_disposable_until`] outside a stage.
#[cfg(test)]
fn verify_disposable(row: &WorkCopy, roots: &[PathBuf]) -> io::Result<()> {
    verify_disposable_until(row, roots, None)
}

/// Remove a clone owned by this operation; a stage deadline bounds its last read.
pub(super) fn delete_clone(
    path: &Path,
    end: Option<Instant>,
    unlink: &dyn Fn() -> bool,
) -> io::Result<()> {
    #[cfg(windows)]
    super::windows_acl::restore_managed_cache_acl_until(path, end)?;
    cleanup_policy::last_step(end, unlink, || fs::remove_dir_all(path))
}

/// Recheck the locked registry row, then apply the journaled cleanup.
fn remove_disposable(
    row: &WorkCopy,
    roots: &[PathBuf],
    state: Option<&Path>,
    end: Instant,
    can_remove: impl FnOnce(&Path) -> io::Result<bool>,
    unlink: &dyn Fn() -> bool,
) -> io::Result<()> {
    verify_disposable_until(row, roots, Some(end))?;
    check_removal_evidence(&row.path, end, can_remove)?;
    cleanup_policy::remove_until(
        &row.path,
        row.repository.as_deref(),
        state,
        "ended-disposable-work-copy",
        Some(end),
        || {
            verify_disposable_until(row, roots, Some(end))?;
            if Instant::now() >= end {
                let message = "cleanup budget protects checkout";
                return Err(io::Error::new(io::ErrorKind::TimedOut, message));
            }
            delete_clone(&row.path, Some(end), unlink)
        },
    )
}

/// Apply the same protection checks to a planned removal and an actual unlink.
fn check_removal_evidence(
    path: &Path,
    end: Instant,
    can_remove: impl FnOnce(&Path) -> io::Result<bool>,
) -> io::Result<()> {
    let late = || Instant::now() >= end;
    if !late() && can_remove(path)? && !late() {
        return Ok(());
    }
    let kind = match late() {
        true => io::ErrorKind::TimedOut,
        false => io::ErrorKind::Other,
    };
    let message = "cleanup budget or process inventory protects checkout";
    Err(io::Error::new(kind, message))
}

#[cfg(test)]
#[path = "reap_kinds_tests.rs"]
mod kinds_tests;
#[cfg(test)]
#[path = "reap_order_tests.rs"]
mod order_tests;
#[cfg(test)]
#[path = "reap_proof_tests.rs"]
mod proof_tests;
#[cfg(test)]
#[path = "reap_tests.rs"]
mod tests;
