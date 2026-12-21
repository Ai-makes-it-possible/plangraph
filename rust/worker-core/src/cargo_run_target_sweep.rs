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
    let freed = match state {
        Some(state) => sweep(primary, Sweep::Idle { state, apply, now }, report),
        None => Ok(0),
    }?;
    #[cfg(unix)]
    sweep_check_locks(&cargo_pool::pool_root(primary)?, state, apply, report)?;
    Ok(freed)
}

/// Disposable fast checks never reuse their target names. Keep reusable locks for their next owner.
#[cfg(unix)]
fn sweep_check_locks(
    root: &Path,
    state: Option<&Path>,
    apply: bool,
    report: &mut Report,
) -> io::Result<()> {
    match root.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(io::Error::other("Cargo pool is not a real directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let repo = crate::cleanup_policy::enclosing_repo(root)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(target) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".plangraph-lock"))
        else {
            continue;
        };
        let disposable = target
            .strip_prefix(cargo_pool::TEMPORARY_CHECK_PREFIX)
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
            });
        if !disposable || !entry.file_type()?.is_file() {
            continue;
        }
        let lock = entry.path();
        match remove_check_lock(root, &lock, target, apply, repo, state) {
            Ok(true) => report.actions.push(format!(
                "{} orphaned Cargo lock {}",
                if apply { "removed" } else { "would remove" },
                lock.display()
            )),
            Ok(false) => {}
            Err(error) => report.skipped.push(format!("{} ({error})", lock.display())),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn remove_check_lock(
    root: &Path,
    lock: &Path,
    target: &str,
    apply: bool,
    repo: Option<&Path>,
    state: Option<&Path>,
) -> io::Result<bool> {
    use crate::cargo_cache::CacheLease;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let missing_target = |candidate: &Path| {
        candidate
            .with_file_name(target)
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    };
    if !missing_target(lock) {
        return Ok(false);
    }
    // Open the existing inode. A competing sweep must never recreate a lock it just removed.
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let stamp = file.metadata()?;
    if !stamp.is_file() || stamp.len() != 0 || stamp.nlink() != 1 {
        return Ok(false);
    }
    let Some(_lease) = CacheLease::try_exclusive_file(file)? else {
        return Ok(false);
    };
    remove_guarded_if(
        root,
        lock,
        apply,
        (repo, state, "orphaned-fast-check-lock"),
        |resolved| {
            missing_target(resolved)
                && resolved.symlink_metadata().is_ok_and(|current| {
                    current.is_file()
                        && current.len() == 0
                        && current.nlink() == 1
                        && (current.dev(), current.ino()) == (stamp.dev(), stamp.ino())
                })
        },
    )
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
