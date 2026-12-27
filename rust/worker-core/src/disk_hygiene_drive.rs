//! Configured drive pressure reclamation of owned Cargo output.
use crate::{
    cargo_cache::{CacheLease, ExclusiveLease},
    cleanup_policy::Policy,
    disk_hygiene::{
        display_path, Candidate, Device, FinalProof, HygieneInventory, HygieneReport, Thresholds,
    },
    disk_runtime,
};
use std::{
    fs::OpenOptions,
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Instant, SystemTime},
};

#[path = "disk_hygiene_drive_parked.rs"]
mod parked;
#[path = "disk_hygiene_drive_settings.rs"]
mod settings;
pub use settings::{configured, DriveLimits};
#[path = "disk_hygiene_drive_targets.rs"]
mod targets;
pub(crate) use targets::owning_mount;
pub use targets::Targets;

/// Measure the allocated bytes and require an uninterrupted ownership walk under the lease.
fn measure(item: Candidate, end: Instant) -> io::Result<FinalProof> {
    let mut proof = FinalProof::begin_pressure(item).map_err(io::Error::other)?;
    if !proof
        .advance(|| Instant::now() < end)
        .map_err(io::Error::other)?
    {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(proof)
}

impl FinalProof {
    /// Hold Cargo's own build locks and nested Plangraph target leases without waiting.
    fn build_locks(&self) -> io::Result<Vec<ExclusiveLease>> {
        self.measured_paths()
            .filter(|path| {
                path.file_name().is_some_and(|name| {
                    crate::cargo_run_target::is_cargo_build_lock(name)
                        || name.as_encoded_bytes().ends_with(b".plangraph-lock")
                })
            })
            .map(|path| {
                let file = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(path)?;
                if !file.metadata()?.is_file() {
                    return Err(io::Error::other("build lock is not a regular file"));
                }
                CacheLease::try_exclusive_file(file)?.ok_or_else(|| io::Error::other("leased"))
            })
            .collect()
    }
}

/// Own only a configured or already trusted target, including its recoverable parked leaf.
fn candidate(original: &Path, path: &Path, drive: &DriveLimits) -> io::Result<Candidate> {
    let mut item = Candidate::new(
        path.to_path_buf(),
        drive.mount.clone(),
        SystemTime::UNIX_EPOCH,
    )?;
    if item.identity.0 != drive.mount.metadata()?.dev() {
        return Err(io::Error::other(
            "build output is outside its configured drive",
        ));
    }
    item.scope = original.to_path_buf();
    item.lease_root = original.to_path_buf();
    Ok(item)
}

/// Require complete local process evidence and honor all visible references to the output.
fn require_idle(rows: HygieneInventory, path: &Path) -> io::Result<()> {
    rows.pressure_block(path)
        .map_or(Ok(()), |reason| Err(io::Error::other(reason)))
}

/// Keep a whole target when a nested build directory still belongs to an active or protected run.
fn protect_nested_runs(
    proof: &FinalProof,
    root: &Path,
    state: &Path,
    end: Instant,
) -> io::Result<()> {
    let policy = Policy::load()?;
    let runs = crate::sweep_runs::RunIndex::default();
    for path in proof
        .measured_paths()
        .filter(|path| path.parent() == Some(root))
    {
        let Some(name) = path
            .file_name()
            .filter(|name| crate::cargo_run_target::is_run_target_name(name))
        else {
            continue;
        };
        let Some(id) = name.to_str() else {
            return Err(io::Error::other("unreadable run target name"));
        };
        let owner =
            crate::sweep_runs::target_run_ownership_in(&runs, state, id, Some(end), &policy)?;
        if owner.active || owner.protected {
            return Err(io::Error::other(
                "nested Cargo target belongs to an active or protected run",
            ));
        }
    }
    Ok(())
}

/// Credit completed deletions and carry pressure sample errors back to the pass.
#[allow(clippy::too_many_arguments)]
fn reclaim_drive<'a>(
    drive: &DriveLimits,
    roots: impl Iterator<Item = (&'a Path, bool)>,
    report: &mut HygieneReport,
    state: &Path,
    end: Instant,
    inventory: &dyn Fn(Instant) -> io::Result<HygieneInventory>,
    protection: &dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    sample: &dyn Fn(Instant) -> io::Result<u64>,
    before_unlink: &dyn Fn() -> bool,
) -> io::Result<()> {
    let mut free = sample(end)?;
    let started = free;
    let mut credited = 0u64;
    let mut ready = Vec::new();
    let alarm = drive.alarm.unwrap_or(0);
    let cleanup = drive.cleanup.unwrap_or(0);
    report.summary.alarm |= started < alarm;
    for (original, linked) in roots {
        let recovery = parked::pending(original)?;
        if recovery.is_none() && free >= cleanup {
            continue;
        }
        let path = recovery.as_deref().unwrap_or(original);
        let Ok(item) = candidate(original, path, drive) else {
            continue;
        };
        if let Some(reason) = protection(&item, end)? {
            report.keep_boundary(original.to_path_buf(), reason);
            continue;
        }
        match measure(item.clone(), end) {
            Ok(proof) => ready.push((proof.measured_output().0, item, recovery.is_some(), linked)),
            Err(error) => report
                .summary
                .skip_failed(original, "pressure measurement: ", &error),
        }
    }
    ready.sort_by(|(a, first, ..), (b, second, ..)| b.cmp(a).then(first.scope.cmp(&second.scope)));
    for (_, item, recovery, linked) in ready {
        if Instant::now() >= end {
            report.keep_boundary(item.scope, "run_budget");
            continue;
        }
        if !recovery && free >= cleanup {
            continue;
        }
        let apply = !report.summary.dry_run;
        if apply {
            free = sample(end)?;
            if !recovery && free >= cleanup {
                continue;
            }
        }
        let mut removed = None;
        if let Err(error) = reclaim_one(
            &item,
            recovery,
            linked,
            apply,
            state,
            end,
            inventory,
            protection,
            before_unlink,
            &mut removed,
        ) {
            report
                .summary
                .skip_failed(&item.scope, "pressure cleanup: ", &error);
        }
        let Some((bytes, credit)) = removed else {
            continue;
        };
        let before = free;
        if apply {
            credited = credited.saturating_add(credit);
            report.summary.freed_bytes = report.summary.freed_bytes.saturating_add(credit);
            crate::hygiene_watchdog::freed(credit);
            // Keep the action visible even when the follow-up probe fails.
            let after = sample(end);
            record_action(
                report,
                &item.scope,
                bytes,
                recovery,
                before,
                after.as_ref().ok().copied(),
            );
            free = after?;
        } else {
            let projected = report.summary.projected.project(&item.scope, credit);
            free = free.saturating_add(projected);
            record_action(report, &item.scope, bytes, recovery, before, Some(free));
        }
    }
    let id = drive.mount.metadata()?.dev();
    let mut row = Device::new(
        id,
        drive.mount.clone(),
        Some(started),
        Thresholds {
            alarm_free_bytes: alarm,
            cleanup_free_bytes: cleanup,
        },
    );
    row.freed_bytes = credited;
    row.end_free_bytes = Some(if report.summary.dry_run {
        started
    } else {
        free
    });
    report.add_outer_drive(row);
    Ok(())
}

/// Revalidate under the target and build locks and report deletion independently of later errors.
#[allow(clippy::too_many_arguments)]
fn reclaim_one(
    item: &Candidate,
    recovery: bool,
    linked: bool,
    apply: bool,
    state: &Path,
    end: Instant,
    inventory: &dyn Fn(Instant) -> io::Result<HygieneInventory>,
    protection: &dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    before_unlink: &dyn Fn() -> bool,
    removed: &mut Option<(u64, u64)>,
) -> io::Result<()> {
    let original = &item.scope;
    let proof = measure(item.clone(), end)?;
    if crate::cargo_pool_trim::hygiene_slot_leased(original, state, true)? {
        return Err(io::Error::other("target lease record is active"));
    }
    let locks = proof.build_locks()?;
    protect_nested_runs(&proof, &item.path, state, end)?;
    let check = |path: &Path| {
        disk_runtime::with_cleanup_fds(locks.iter().map(ExclusiveLease::file), || {
            require_idle(inventory(end)?, path)
        })
    };
    if let Some(reason) = protection(item, end)? {
        return Err(io::Error::other(reason));
    }
    // For recovery use the parked path. A replacement at the original name is independent.
    if !recovery || !apply {
        check(&item.path)?;
    }
    let policy = Policy::load()?;
    if recovery {
        policy.check_relocated(original, &item.path, None, Some(end))?;
    } else {
        policy.check_until(original, None, Some(end))?;
    }
    if !proof.unchanged(end) {
        return Err(io::Error::other("build output changed since measurement"));
    }
    let (bytes, credit) = proof.measured_output();
    if !apply {
        *removed = Some((bytes, credit));
        return Ok(());
    }
    let mut retained_root_bytes = None;
    let result = crate::cleanup_policy::remove_until(
        original,
        None,
        Some(state),
        "disk-hygiene-drive-pressure",
        Some(end),
        || {
            crate::cleanup_policy::last_step(Some(end), before_unlink, || {
                parked::remove(
                    original,
                    item.identity,
                    recovery,
                    linked,
                    end,
                    &mut retained_root_bytes,
                    |path| {
                        if !proof.unchanged_after_rename(path, end) {
                            return Err(io::Error::other(
                                "parked output changed after measurement",
                            ));
                        }
                        let mut moved = item.clone();
                        moved.path = path.to_path_buf();
                        if let Some(reason) = protection(&moved, end)? {
                            return Err(io::Error::other(reason));
                        }
                        protect_nested_runs(&proof, &item.path, state, end)?;
                        check(path)
                    },
                )
            })
        },
    );
    if let Some(retained) = retained_root_bytes {
        *removed = Some((
            bytes.saturating_sub(retained),
            credit.saturating_sub(retained),
        ));
    }
    result
}

/// Report both observed volumes, or the projected free space in a preview.
fn record_action(
    report: &mut HygieneReport,
    path: &Path,
    bytes: u64,
    recovery: bool,
    before: u64,
    after: Option<u64>,
) {
    let verb = if report.summary.dry_run {
        "would-remove"
    } else {
        "removed"
    };
    let path = display_path(path);
    let reason = if recovery {
        "parked_build_output"
    } else {
        "outer_drive_pressure"
    };
    let after = after.map_or("unavailable".to_owned(), |value| value.to_string());
    report.summary.actions.push(format!("{verb} {path} bytes={bytes} reason={reason} outer_free_before={before} outer_free_after={after}"));
}

#[cfg(test)]
#[path = "disk_hygiene_drive_tests.rs"]
mod tests;
