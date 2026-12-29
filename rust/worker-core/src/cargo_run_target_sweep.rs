//! Scheduled and pressure-triggered eviction of private Rust build targets.
use super::*;
use crate::{cleanup_policy::Policy, sweep_runs};

#[derive(Clone, Copy)]
enum Sweep<'a> {
    Idle {
        state: &'a Path,
        apply: bool,
        now: SystemTime,
    },
    #[cfg(target_os = "linux")]
    Pressure(&'a crate::automatic_reap::Cleanup<'a>),
}

impl Sweep<'_> {
    /// Use the same ownership reader with the pressure pass deadline when applicable.
    fn owner(self, id: &str, policy: &Policy) -> io::Result<sweep_runs::TargetRunOwnership> {
        match self {
            Self::Idle { state, .. } => sweep_runs::target_run_ownership(state, id, None, policy),
            #[cfg(target_os = "linux")]
            Self::Pressure(cleanup) => {
                sweep_runs::target_run_ownership(cleanup.state, id, Some(cleanup.end), policy)
            }
        }
    }
}

/// Remove the targets of dead runs after the appropriate idle grace.
pub fn sweep_run_targets(
    primary: &Path,
    state: Option<&Path>,
    apply: bool,
    report: &mut Report,
) -> io::Result<u64> {
    sweep_at(primary, state, apply, SystemTime::now(), report)
}

/// Run the scheduled sweep against an explicit clock.
#[doc(hidden)]
pub fn sweep_at_for_tests(
    primary: &Path,
    state: Option<&Path>,
    apply: bool,
    now: SystemTime,
    report: &mut Report,
) -> io::Result<u64> {
    sweep_at(primary, state, apply, now, report)
}

/// Use the supplied clock for the scheduled idle sweep.
fn sweep_at(
    primary: &Path,
    state: Option<&Path>,
    apply: bool,
    now: SystemTime,
    report: &mut Report,
) -> io::Result<u64> {
    match state {
        Some(state) => sweep(primary, Sweep::Idle { state, apply, now }, report),
        None => Ok(0),
    }
}

/// Reclaim an owned, tagged target under pressure without waiting for idle grace.
#[cfg(target_os = "linux")]
pub(crate) fn sweep_run_targets_under_pressure(
    primary: &Path,
    cleanup: &crate::automatic_reap::Cleanup<'_>,
    report: &mut Report,
) -> io::Result<()> {
    sweep(primary, Sweep::Pressure(cleanup), report).map(drop)
}

/// Apply common private-target ownership rules before admitting the selected removal policy.
fn sweep(primary: &Path, scope: Sweep<'_>, report: &mut Report) -> io::Result<u64> {
    let root = cargo_pool::pool_root(primary)?;
    let mut targets = run_targets(primary);
    match scope {
        Sweep::Idle { .. } => targets.extend(seed_scratch_dirs(&root)),
        #[cfg(target_os = "linux")]
        Sweep::Pressure(cleanup) if !targets.is_empty() => {
            cleanup.root(&root)?;
        }
        #[cfg(target_os = "linux")]
        Sweep::Pressure(_) => {}
    }
    let mut freed = 0u64;
    for dir in targets {
        let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let idle = match scope {
            Sweep::Idle { state, now, .. } => {
                let Some(lock) = try_exclusive_lease(&dir)? else {
                    report.skipped.push(format!("{} (busy)", dir.display()));
                    continue;
                };
                let stamp = fs::metadata(dir.join(STAMP))
                    .or_else(|_| fs::metadata(&dir))
                    .and_then(|meta| meta.modified())
                    .unwrap_or(now);
                let age = now.duration_since(stamp).unwrap_or_default();
                let cancelled = age < TERMINAL_GRACE && sweep_runs::cancelled_target(state, name);
                if age < MISSING_GRACE && !cancelled {
                    report
                        .skipped
                        .push(format!("{} (idle grace)", dir.display()));
                    continue;
                }
                Some((lock, age, cancelled))
            }
            #[cfg(target_os = "linux")]
            Sweep::Pressure(cleanup) => {
                cleanup.check_time()?;
                None
            }
        };
        let policy = Policy::load()?;
        let owner = match scope.owner(name, &policy) {
            Ok(owner) => owner,
            Err(error) => {
                #[cfg(target_os = "linux")]
                if matches!(scope, Sweep::Pressure(_)) {
                    crate::automatic_reap::keep(report, &dir, error);
                    continue;
                }
                return Err(error);
            }
        };
        if let Some(reason) = owner_refusal(&owner) {
            report.skipped.push(format!("{} ({reason})", dir.display()));
            continue;
        }
        match scope {
            Sweep::Idle { state, apply, .. } => {
                let (_lease, age, cancelled) = idle.expect("idle lease held");
                let grace = if owner.known {
                    TERMINAL_GRACE
                } else {
                    MISSING_GRACE
                };
                if age < grace && !cancelled {
                    report
                        .skipped
                        .push(format!("{} (idle grace)", dir.display()));
                    continue;
                }
                freed = freed.saturating_add(remove_idle(
                    &root,
                    &dir,
                    state,
                    owner.repo.as_deref(),
                    apply,
                    report,
                )?);
            }
            #[cfg(target_os = "linux")]
            Sweep::Pressure(cleanup) => {
                let result = pressure_owner(owner).and_then(|repo| {
                    let receipt = cargo_pool::lease_file_path(&dir)?;
                    cleanup.target(
                        &root,
                        &dir,
                        &repo,
                        Some(&receipt),
                        || {
                            let fresh = pressure_owner(scope.owner(name, &policy)?)?;
                            if fresh == repo {
                                Ok(())
                            } else {
                                Err(io::Error::other("run target owner changed"))
                            }
                        },
                        report,
                    )
                });
                if let Err(error) = result {
                    crate::automatic_reap::keep(report, &dir, error);
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    if let Sweep::Idle { state, apply, now } = scope {
        freed = freed.saturating_add(sweep_hand_seed_scratch(primary, state, apply, now, report)?);
    }
    Ok(freed)
}

/// Reclaim abandoned hand seeds under the same directory lock their copier holds.
#[cfg(target_os = "linux")]
fn sweep_hand_seed_scratch(
    primary: &Path,
    state: &Path,
    apply: bool,
    now: SystemTime,
    report: &mut Report,
) -> io::Result<u64> {
    let Ok(target) = crate::cargo_build_target::native_directory(primary) else {
        return Ok(0);
    };
    let Ok(dir) = crate::hand_writer_output::open_owned_directory(&target) else {
        return Ok(0);
    };
    let Some(_lease) = hand_seed::lock_target(&dir)? else {
        return Ok(0);
    };
    let mut freed = 0u64;
    for scratch in seed_scratch_dirs(&crate::disk_runtime::fd_path(&dir)) {
        let modified = scratch.symlink_metadata().and_then(|meta| meta.modified());
        if modified
            .is_ok_and(|stamp| now.duration_since(stamp).unwrap_or_default() >= MISSING_GRACE)
        {
            freed = freed.saturating_add(remove_idle(
                &target,
                &target.join(scratch.file_name().unwrap()),
                state,
                None,
                apply,
                report,
            )?);
        }
    }
    Ok(freed)
}

/// Reject active and protected owners before either removal policy can proceed.
fn owner_refusal(owner: &sweep_runs::TargetRunOwnership) -> Option<&'static str> {
    if owner.protected {
        return Some("protected project");
    }
    if owner.active {
        return Some("live run");
    }
    None
}

/// Pressure cleanup requires a recorded, unambiguous terminal owner.
#[cfg(target_os = "linux")]
fn pressure_owner(owner: sweep_runs::TargetRunOwnership) -> io::Result<PathBuf> {
    if let Some(reason) = owner_refusal(&owner) {
        return Err(io::Error::other(reason));
    }
    owner
        .repo
        .filter(|_| owner.known)
        .ok_or_else(|| io::Error::other("no terminal run owner"))
}

/// Apply scheduled eviction after the age and lease checks.
fn remove_idle(
    root: &Path,
    dir: &Path,
    state: &Path,
    repo: Option<&Path>,
    apply: bool,
    report: &mut Report,
) -> io::Result<u64> {
    let bytes = slot_size(dir).unwrap_or(0);
    match remove_idle_target(
        root,
        dir,
        apply,
        (repo, Some(state), "dead-run-cargo-target"),
    ) {
        Ok(true) => {
            if apply {
                if let Ok(receipt) = cargo_pool::lease_file_path(dir) {
                    let _ = fs::remove_file(receipt);
                }
            }
            report.actions.push(format!(
                "{} {} (dead run target)",
                if apply { "removed" } else { "would-remove" },
                dir.display(),
            ));
            Ok(bytes)
        }
        Ok(false) => {
            report.skipped.push(format!(
                "{} (active reference or process evidence unavailable)",
                dir.display()
            ));
            Ok(0)
        }
        Err(error) => {
            report.skipped.push(format!("{} ({error})", dir.display()));
            Ok(0)
        }
    }
}
