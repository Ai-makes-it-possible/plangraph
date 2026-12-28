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
    cell::Cell,
    collections::BTreeSet,
    fs::OpenOptions,
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};

#[path = "disk_hygiene_drive_parked.rs"]
mod parked;
#[path = "disk_hygiene_drive_settings.rs"]
mod settings;
use settings::VolumeReading;
pub use settings::{configured, sample_final, DriveLimits};
#[path = "disk_hygiene_drive_targets.rs"]
mod targets;
pub(crate) use targets::owning_mount;
pub use targets::Targets;

impl DriveLimits {
    fn thresholds(&self) -> Thresholds {
        Thresholds {
            alarm_free_bytes: self.alarm.unwrap_or(0),
            cleanup_free_bytes: self.cleanup.unwrap_or(0),
        }
    }
}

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
                CacheLease::try_exclusive_file(file)?
                    .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "leased"))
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

/// Keep a whole target when a nested build directory still belongs to an active or protected run.
fn protect_nested_runs(
    proof: &FinalProof,
    root: &Path,
    state: &Path,
    end: Instant,
    protected: &Cell<bool>,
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
            protected.set(true);
            return Err(io::Error::other(
                "nested Cargo target belongs to an active or protected run",
            ));
        }
    }
    Ok(())
}

/// Credit each deletion and preserve the last good drive reading when a follow-up sample fails.
#[allow(clippy::too_many_arguments)]
fn reclaim_drive<'a>(
    drive: &DriveLimits,
    roots: impl Iterator<Item = (&'a Path, bool)>,
    report: &mut HygieneReport,
    state: &Path,
    end: Instant,
    inventory: &dyn Fn(Instant) -> io::Result<HygieneInventory>,
    protection: &dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    sample: &dyn Fn(Instant) -> io::Result<VolumeReading>,
    before_unlink: &dyn Fn() -> bool,
    handled: &mut BTreeSet<PathBuf>,
) -> io::Result<()> {
    let started = sample(end)?;
    let device = started.device;
    let reading = |end| {
        let next = sample(end)?;
        if next.device != device {
            return Err(io::Error::other("configured drive changed during cleanup"));
        }
        Ok(next)
    };
    let limits = drive.thresholds();
    let mut row = Device::new(device, drive.mount.clone(), Some(started.free), limits);
    row.observe(Some(started.free), started.observed_at);
    let ready = rank_pressure_targets(
        drive,
        roots,
        started.free < limits.cleanup_free_bytes,
        report,
        end,
        protection,
        handled,
    );
    let apply = !report.summary.dry_run;
    let mut free = started.free;
    let result = (|| {
        for (_, item, recovery, linked) in ready {
            if !recovery && free >= limits.cleanup_free_bytes {
                continue;
            }
            if Instant::now() >= end {
                report.keep_boundary(item.scope, "run_budget");
                continue;
            }
            if apply {
                let next = reading(end)?;
                free = next.free;
                row.observe(Some(free), next.observed_at);
                if !recovery && free >= limits.cleanup_free_bytes {
                    continue;
                }
            }
            let proof = match measure(item.clone(), end) {
                Ok(proof) => proof,
                Err(error) => {
                    report
                        .summary
                        .skip_failed(&item.scope, "pressure measurement: ", &error);
                    continue;
                }
            };
            let measured = proof.measured_output().0;
            let mut removed = parked::Progress::default();
            let protected = Cell::new(false);
            if let Err(error) = reclaim_one(
                &item,
                proof,
                recovery,
                linked,
                started.free < limits.cleanup_free_bytes,
                apply,
                state,
                end,
                inventory,
                protection,
                before_unlink,
                &mut removed,
                &protected,
            ) {
                report
                    .summary
                    .skip_failed(&item.scope, "pressure cleanup: ", &error);
            }
            // Recovery covers the parked leaf, so a replacement at the old name stays eligible.
            if recovery || removed.parked || removed.complete || protected.get() {
                handled.insert(item.path.clone());
            }
            let Some(credit) = removed.credit else {
                continue;
            };
            let (verb, bytes, after) = if apply {
                row.freed_bytes = row.freed_bytes.saturating_add(credit);
                let total = report
                    .devices
                    .get_mut(&device)
                    .map_or(&mut report.summary.freed_bytes, |inner| {
                        &mut inner.freed_bytes
                    });
                *total = total.saturating_add(credit);
                crate::hygiene_watchdog::freed(credit);
                let (verb, bytes) = if removed.complete {
                    ("removed", measured)
                } else {
                    ("partially-removed", credit)
                };
                (
                    verb,
                    bytes,
                    reading(end).map(|sample| (sample.free, Some(sample.observed_at))),
                )
            } else {
                let projected = report.summary.projected.project(&item.path, credit);
                if let Some(inner) = report.devices.get_mut(&device) {
                    inner.projected_bytes = inner.projected_bytes.saturating_add(projected);
                }
                (
                    "would-remove",
                    measured,
                    Ok((free.saturating_add(projected), None)),
                )
            };
            record_action(
                report,
                verb,
                &item.scope,
                bytes,
                recovery,
                free,
                after.as_ref().ok().map(|(free, _)| *free),
            );
            let (available, observed_at) = after?;
            free = available;
            if let Some(observed_at) = observed_at {
                row.observe(Some(free), observed_at);
            }
        }
        Ok(())
    })();
    report.outer_drives.push(row);
    result
}

/// Rank whole outputs, leaving candidates outside the outer pressure rule for ordinary cleanup.
fn rank_pressure_targets<'a>(
    drive: &DriveLimits,
    roots: impl Iterator<Item = (&'a Path, bool)>,
    under_pressure: bool,
    report: &mut HygieneReport,
    end: Instant,
    protection: &dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    handled: &mut BTreeSet<PathBuf>,
) -> Vec<(u64, Candidate, bool, bool)> {
    let mut ready = Vec::new();
    for (original, linked) in roots {
        let recovery = match parked::pending(original) {
            Ok(recovery) => recovery,
            Err(error) => {
                report
                    .summary
                    .skip_failed(original, "pressure parking: ", &error);
                continue;
            }
        };
        if recovery.is_none() && !under_pressure {
            continue;
        }
        let path = recovery.as_deref().unwrap_or(original);
        let Ok(item) = candidate(original, path, drive) else {
            continue;
        };
        match protection(&item, end) {
            Ok(None) => (),
            Ok(Some(reason)) => {
                report.keep_boundary(original.to_path_buf(), reason);
                handled.insert(path.to_path_buf());
                continue;
            }
            Err(error) => {
                report
                    .summary
                    .skip_failed(original, "pressure protection: ", &error);
                if error.kind() != io::ErrorKind::TimedOut {
                    handled.insert(path.to_path_buf());
                }
                continue;
            }
        }
        match measure(item.clone(), end) {
            Ok(proof) => ready.push((proof.measured_output().0, item, recovery.is_some(), linked)),
            Err(error) => report
                .summary
                .skip_failed(original, "pressure measurement: ", &error),
        }
    }
    ready.sort_by(|(a, first, ..), (b, second, ..)| b.cmp(a).then(first.scope.cmp(&second.scope)));
    ready
}

/// Revalidate under the locks and track shared protection separately from parking and deletion.
#[allow(clippy::too_many_arguments)]
fn reclaim_one(
    item: &Candidate,
    proof: FinalProof,
    recovery: bool,
    linked: bool,
    under_pressure: bool,
    apply: bool,
    state: &Path,
    end: Instant,
    inventory: &dyn Fn(Instant) -> io::Result<HygieneInventory>,
    protection: &dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    before_unlink: &dyn Fn() -> bool,
    removed: &mut parked::Progress,
    protected: &Cell<bool>,
) -> io::Result<()> {
    let original = &item.scope;
    if crate::cargo_pool_trim::hygiene_slot_leased(original, state, true)
        .inspect_err(|_| protected.set(true))?
    {
        protected.set(true);
        return Err(io::Error::other("target lease record is active"));
    }
    let locks = proof.build_locks().inspect_err(|_| protected.set(true))?;
    let checkout = original
        .ancestors()
        .skip(1)
        .take_while(|parent| parent.starts_with(&item.boundary))
        .find(|parent| parent.join(".git").symlink_metadata().is_ok())
        .filter(|_| crate::private_targets::has_cache_tag(&item.path));
    let check_cargo = |path: &Path| {
        if let Some(checkout) = checkout {
            if checkout.join(".git").is_dir() {
                crate::automatic_reap::hosted_writer_origin(checkout, end)?;
            }
            if !crate::main_target::ignored_cargo_output(checkout, original, path, end)? {
                return Err(io::Error::other("target is not ignored Cargo output"));
            }
            let cutoff = crate::automatic_reap::cargo_cutoff(SystemTime::now(), under_pressure);
            crate::automatic_reap::require_cargo_age(path, cutoff, end)?;
        }
        Ok(())
    };
    check_cargo(&item.path)?;
    protect_nested_runs(&proof, &item.path, state, end, protected)?;
    let check = |path: &Path| {
        disk_runtime::with_cleanup_fds(locks.iter().map(ExclusiveLease::file), || {
            let rows = inventory(end).inspect_err(|error| {
                if error.kind() != io::ErrorKind::TimedOut {
                    protected.set(true);
                }
            })?;
            let reason = if checkout.is_some() {
                rows.parked_output_block(path, original)?
            } else {
                rows.pressure_block(path)
            };
            if let Some(reason) = reason {
                protected.set(
                    checkout.is_some()
                        || rows.own_processes_complete != Some(true)
                        || rows.blocks(path),
                );
                return Err(io::Error::other(reason));
            }
            Ok(())
        })
    };
    if let Some(reason) = protection(item, end).inspect_err(|error| {
        if error.kind() != io::ErrorKind::TimedOut {
            protected.set(true);
        }
    })? {
        protected.set(true);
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
    if !apply {
        removed.credit = Some(proof.measured_output().1);
        return Ok(());
    }
    crate::cleanup_policy::remove_until(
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
                    removed,
                    |path| {
                        if !proof.unchanged_after_rename(path, end) {
                            return Err(io::Error::other(
                                "parked output changed after measurement",
                            ));
                        }
                        check_cargo(path)?;
                        let mut moved = item.clone();
                        moved.path = path.to_path_buf();
                        if let Some(reason) = protection(&moved, end)? {
                            return Err(io::Error::other(reason));
                        }
                        protect_nested_runs(&proof, &item.path, state, end, protected)?;
                        check(path)
                    },
                )
            })
        },
    )
}

/// Report both observed volumes, or the projected free space in a preview.
fn record_action(
    report: &mut HygieneReport,
    verb: &str,
    path: &Path,
    bytes: u64,
    recovery: bool,
    before: u64,
    after: Option<u64>,
) {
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
#[path = "disk_hygiene_drive_process_tests.rs"]
mod process_tests;
#[cfg(test)]
#[path = "disk_hygiene_drive_tests.rs"]
mod tests;
