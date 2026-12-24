//! Scheduled cleanup of terminal disposable clones and per-project storage accounting.

use super::{local_host, CopyState, Registry, WorkCopy};
use crate::{
    cleanup_policy,
    disk_hygiene::Report,
    git::{git, git_stdin},
    work_disks::{self, CheckoutKind},
    workspace_launch::git_worktree_path,
};
use serde::Serialize;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::Instant,
};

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

/// An ended checkout that is gone while the directory that held it still stands: its removal
/// was done and not recorded. A drive that is not mounted has no such directory.
fn removal_unrecorded(row: &WorkCopy) -> bool {
    row.present
        && matches!(row.state, CopyState::Ended | CopyState::Merged)
        && row
            .path
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        && row.path.parent().is_some_and(Path::is_dir)
}

/// Record the removals that a process stopped between the delete and its commit left out.
fn record_removals(registry: &mut Registry, host: &str) -> io::Result<()> {
    for row in registry.local_copies(host)? {
        if removal_unrecorded(&row) {
            // Asked again under the lock: a new checkout can stand at the path by now.
            let recorded = registry.reap_ended(host, &row.path, |fresh| {
                let gone = removal_unrecorded(fresh);
                gone.then_some(()).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "a checkout stands there again")
                })
            });
            match recorded {
                // The row changed before the lock: its new holder keeps it.
                Err(error) if error.kind() == io::ErrorKind::NotFound => eprintln!(
                    "work-copy removal of {} not recorded: {error}",
                    row.path.display()
                ),
                other => other?,
            }
        }
    }
    Ok(())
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
    for row in rows
        .iter()
        .filter(|row| row.present && row.kind != CheckoutKind::Runs)
    {
        if Instant::now() >= end {
            report
                .skipped
                .push("work-copy reaper budget exhausted".into());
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

/// Require a terminal managed clone with no unique commits or working changes.
fn verify_disposable_until(
    row: &WorkCopy,
    roots: &[PathBuf],
    end: Option<Instant>,
) -> io::Result<()> {
    if row.state == CopyState::Live {
        return Err(io::Error::other("checkout is still live"));
    }
    if !matches!(row.state, CopyState::Ended | CopyState::Merged) || row.kind == CheckoutKind::Runs
    {
        return Err(io::Error::other("checkout has no verified end state"));
    }
    let path = &row.path;
    let canonical = git_worktree_path(&path.canonicalize()?);
    if &canonical != path
        || !path.join(".git").symlink_metadata()?.is_dir()
        || !roots.iter().any(|root| {
            work_disks::project_root(root, &row.project, row.kind)
                .is_ok_and(|parent| path.parent() == Some(parent.as_path()))
        })
    {
        return Err(io::Error::other(
            "checkout does not match the managed clone identity",
        ));
    }
    let repo = row
        .repository
        .as_deref()
        .ok_or_else(|| io::Error::other("checkout source unknown"))?;
    if git_worktree_path(&repo.canonicalize()?) == canonical {
        return Err(io::Error::other("checkout is the source repository"));
    }
    cleanup_policy::Policy::load()?.check_until(path, Some(repo), end)?;
    #[cfg(target_os = "linux")]
    crate::reap_journal::check_mounts(path)?;
    match row.creation_head.as_deref() {
        Some(base) => verify_published_clone(repo, path, base)?,
        None => verify_empty_clone(path)?,
    }
    if !git(
        path,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
        ],
    )
    .map_err(io::Error::other)?
    .is_empty()
    {
        return Err(io::Error::other("checkout has working changes"));
    }
    Ok(())
}

/// Refuse a partial clone that has acquired any commits or local objects.
fn verify_empty_clone(path: &Path) -> io::Result<()> {
    git(path, &["symbolic-ref", "HEAD"]).map_err(io::Error::other)?;
    let refs = git(
        path,
        &[
            "--no-replace-objects",
            "rev-list",
            "--max-count=1",
            "--all",
            "--reflog",
        ],
    )
    .map_err(io::Error::other)?;
    let objects = git(path, &["count-objects", "-v"]).map_err(io::Error::other)?;
    if !refs.is_empty()
        || !["count: 0", "in-pack: 0"]
            .iter()
            .all(|expected| objects.lines().any(|line| line == *expected))
    {
        return Err(io::Error::other(
            "checkout creation head unknown and Git data exists",
        ));
    }
    Ok(())
}

/// Require the source to retain any commits created after the checkout was registered.
fn verify_published_clone(repo: &Path, path: &Path, base: &str) -> io::Result<()> {
    crate::git::check_rev(base).map_err(io::Error::other)?;
    let unique = git(
        path,
        &[
            "--no-replace-objects",
            "rev-list",
            "--max-count=1",
            "HEAD",
            "--all",
            "--reflog",
            "--not",
            base,
        ],
    )
    .map_err(io::Error::other)?;
    if !unique.is_empty() && !source_retains_refs(repo, path, base)? {
        return Err(io::Error::other("checkout contains unpushed commits"));
    }
    Ok(())
}

/// Require the source repository to retain clone refs and reflog tips under a published ref.
fn source_retains_refs(repo: &Path, clone: &Path, base: &str) -> io::Result<bool> {
    let tips = git(
        clone,
        &[
            "--no-replace-objects",
            "rev-list",
            "--no-walk",
            "HEAD",
            "--all",
            "--reflog",
        ],
    )
    .map_err(io::Error::other)?;
    let revisions = format!("{tips}\n^{base}\n");
    // An object absent from the source also fails the publication check.
    Ok(git_stdin(
        repo,
        &[
            "--no-replace-objects",
            "rev-list",
            "--max-count=1",
            "--not",
            "--branches",
            "--tags",
            "--remotes=origin",
            "--stdin",
        ],
        &revisions,
    )
    .is_ok_and(|commits| commits.is_empty()))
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
                return Err(io::Error::other("cleanup budget protects checkout"));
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
    if Instant::now() >= end || !can_remove(path)? || Instant::now() >= end {
        return Err(io::Error::other(
            "cleanup budget or process inventory protects checkout",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "reap_kinds_tests.rs"]
mod kinds_tests;
#[cfg(test)]
#[path = "reap_tests.rs"]
mod tests;
