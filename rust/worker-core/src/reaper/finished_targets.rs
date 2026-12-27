//! Cache-only reclamation for terminal runs, sharing the automatic reaper's unlink path.
use crate::{
    automatic_reap::{
        hand_writer_apply, hand_writer_roots_for_sampling, has_checkout_target, keep, with_cleanup,
        AutomaticDetails, Cleanup, Mode,
    },
    cargo_cache, cargo_run_target,
    disk_finished_runs::{checkout, owner},
    disk_hygiene::Report,
    reap_journal, reap_run_dirs, sweep_facts,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
#[path = "finished_targets_tests.rs"]
mod tests;

/// Reclaim verified inactive run caches and report any fault that disabled writer cleanup.
pub fn reap_finished_targets() -> io::Result<Report> {
    let (roots, settings_error) = hand_writer_roots_for_sampling();
    with_cleanup(Duration::from_secs(90), &roots, |cleanup, report| {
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
        if let Some(error) = settings_error {
            report.dry_run = !hand_writer_apply();
            if let Some(other) = report.error.replace(error.to_string()) {
                report.skipped.push(other);
            }
        } else {
            cleanup.hand_writers(
                &roots,
                Mode::TargetsOnly,
                &sweep_facts::origin_branch_pulls,
                report,
            );
        }
        if let Err(error) = AutomaticDetails::persist(report, cleanup.state, "host-sync-reap.json")
        {
            report
                .error
                .get_or_insert_with(|| format!("host-sync reap report unavailable: {error}"));
        }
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
        if let Err(error) =
            cargo_run_target::sweep_run_targets_under_pressure(primary, cleanup, report)
        {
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
        if !has_checkout_target(&tree) {
            continue;
        }
        let result = (|| {
            reap_journal::directory(&run)?;
            let _writer = reap_run_dirs::lock_writer(&run)?;
            let Some((repo, record)) = owner(&run, &tree, None)? else {
                return Err(io::Error::other("live run or nonlocal ownership"));
            };
            cleanup.checkout_targets(
                &tree,
                &repo,
                || {
                    if owner(&run, &tree, None)?
                        .is_some_and(|owner| owner.0 == repo && owner.1 == record)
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
