//! Cache-only reclamation for terminal runs, sharing the automatic reaper's unlink path.
use crate::{
    automatic_reap::{hand_writer_roots, keep, with_cleanup, Cleanup, Mode, CARGO_TARGETS},
    cargo_cache, cargo_run_target,
    cleanup_policy::Policy,
    disk_finished_runs::{checkout, owner},
    disk_hygiene::Report,
    reap_journal, reap_run_dirs, sweep_facts, sweep_runs,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
#[path = "finished_targets_tests.rs"]
mod tests;

/// Reclaim only reproducible targets when a release needs disk headroom.
pub fn reap_finished_targets() -> io::Result<Report> {
    with_cleanup(Duration::from_secs(90), |cleanup, report| {
        let (builds, _) = crate::cargo_build_target::inventory();
        let mut primaries: Vec<_> = builds.into_iter().map(|build| build.primary).collect();
        match cargo_cache::shared_cache_roots() {
            Ok(paths) => primaries.extend(paths),
            Err(error) => keep(report, Path::new("Cargo pools"), error),
        }
        primaries.sort_unstable();
        primaries.dedup();
        let managed: Vec<_> = crate::work_disks::configured_roots().collect();
        reap_run_targets(cleanup, &managed, &primaries, report);
        cleanup.hand_writers(
            &hand_writer_roots(),
            Mode::TargetsOnly,
            &sweep_facts::origin_branch_pulls,
            report,
        );
    })
}

/// Look for owned targets in verified checkout and private run-pool layouts.
pub(super) fn reap_run_targets(
    cleanup: &Cleanup<'_>,
    managed: &[PathBuf],
    primaries: &[PathBuf],
    report: &mut Report,
) {
    for primary in primaries {
        if let Err(error) = pool_targets(cleanup, primary, report) {
            keep(report, primary, error);
        }
    }
    let runs = cleanup.state.join("runs");
    if let Err(error) = checkout_targets(cleanup, &runs, managed, report) {
        keep(report, &runs, error);
    }
}

/// Bind each cache to a freshly read local run record inside the known checkout layout.
fn checkout_targets(
    cleanup: &Cleanup<'_>,
    runs: &Path,
    managed: &[PathBuf],
    report: &mut Report,
) -> io::Result<()> {
    let entries = match fs::read_dir(runs) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    reap_journal::directory(runs)?;
    for entry in entries {
        cleanup.check_time()?;
        let run = entry?.path();
        let tree = checkout(&run, managed);
        if !CARGO_TARGETS
            .iter()
            .any(|relative| tree.join(relative).symlink_metadata().is_ok())
        {
            continue;
        }
        let result = (|| {
            reap_journal::directory(&run)?;
            let _writer = reap_run_dirs::lock_writer(&run)?;
            let Some((repo, record)) = owner(&run, &tree)? else {
                return Err(io::Error::other("live run or nonlocal ownership"));
            };
            cleanup.checkout_targets(
                &tree,
                &repo,
                || {
                    if owner(&run, &tree)?.is_some_and(|owner| owner.0 == repo && owner.1 == record)
                    {
                        return Ok(());
                    }
                    Err(io::Error::other("run ownership changed"))
                },
                report,
            );
            Ok(())
        })();
        if let Err(error) = result {
            keep(report, &tree, error);
        }
    }
    Ok(())
}

/// Recheck terminal pool ownership while the reaper holds the private target lease.
fn pool_targets(cleanup: &Cleanup<'_>, primary: &Path, report: &mut Report) -> io::Result<()> {
    let pool = crate::cargo_pool::pool_root(primary)?;
    let targets = cargo_run_target::run_targets(primary);
    if targets.is_empty() {
        return Ok(());
    }
    let pool = cleanup.root(&pool)?;
    let policy = Policy::load()?;
    for target in targets {
        cleanup.check_time()?;
        let result = (|| {
            let id = target
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| io::Error::other("invalid run target name"))?;
            let owner = || -> io::Result<PathBuf> {
                let proof = sweep_runs::target_run_ownership(
                    cleanup.state,
                    id,
                    Some(cleanup.end),
                    &policy,
                )?;
                if proof.protected {
                    return Err(crate::cleanup_policy::protected());
                }
                if proof.active {
                    return Err(io::Error::other("live run owns target"));
                }
                proof
                    .repo
                    .filter(|_| proof.known)
                    .ok_or_else(|| io::Error::other("no terminal run owner"))
            };
            let repo = owner()?;
            cleanup.target(
                &pool,
                &target,
                &repo,
                true,
                || {
                    if owner()? == repo {
                        return Ok(());
                    }
                    Err(io::Error::other("run target owner changed"))
                },
                report,
            )
        })();
        if let Err(error) = result {
            keep(report, &target, error);
        }
    }
    Ok(())
}
