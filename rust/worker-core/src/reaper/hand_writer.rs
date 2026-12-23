//! Safety proofs for removing hand-launched writer clones and their Cargo caches.
use super::{
    checkout_target_paths, hand_writer_report::AutomaticDetails, has_checkout_target, keep,
    reject_protected, root_io, unavailable, with_cleanup, Cleanup, CleanupBusy, Mode, PullReader,
};
use crate::{disk_hygiene::Report, main_target::checked_branch, reap_journal, sweep_facts};
#[path = "hand_writer_git.rs"]
mod git;
#[path = "hand_writer_idle.rs"]
mod idle;
#[path = "hand_writer_proof.rs"]
mod proof;
use proof::CloneProof;
pub(super) use proof::StatusUnreadable;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Read the same site root list for maintenance and disk-pressure passes.
pub fn hand_writer_roots() -> Vec<PathBuf> {
    crate::work_disks::configured_list(env::var_os("PLANGRAPH_HAND_WRITER_ROOTS").as_deref())
        .unwrap_or_default()
}

/// Admit a real configured parent without following a relocated or redirected root.
pub fn validate_hand_writer_root(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.parent().is_none() || path.canonicalize()? != path {
        return Err(io::Error::other("invalid hand-writer root"));
    }
    reap_journal::directory(path).map(drop)
}

/// Require explicit per-host opt-in for both hand-writer cleanup modes.
pub fn hand_writer_apply() -> bool {
    env::var_os("PLANGRAPH_HAND_WRITER_APPLY").is_some_and(|value| value == "1")
}

/// Inspect configured roots and report or apply the authorized removals.
pub fn reap_hand_writers(mode: Mode) -> io::Result<Report> {
    let roots = hand_writer_roots();
    let dry_run = !hand_writer_apply();
    if roots.is_empty() {
        return Ok(Report {
            dry_run,
            ..Report::default()
        });
    }
    match with_cleanup(Duration::from_secs(600), |cleanup, report| {
        cleanup.hand_writers(&roots, mode, &sweep_facts::origin_branch_pulls, report);
        if let Err(error) =
            AutomaticDetails::persist(report, cleanup.state, "hand-writer-reap.json")
        {
            report
                .error
                .get_or_insert_with(|| format!("hand-writer report unavailable: {error}"));
        }
    }) {
        Err(error)
            if error
                .get_ref()
                .is_some_and(|cause| cause.is::<CleanupBusy>()) =>
        {
            Ok(Report {
                dry_run,
                skipped: vec![error.to_string()],
                automatic: AutomaticDetails::busy(),
                ..Report::default()
            })
        }
        result => result,
    }
}

impl Cleanup<'_> {
    /// Run the hand-writer policy for a scheduled or pressure-triggered pass.
    pub(crate) fn hand_writers(
        &self,
        roots: &[PathBuf],
        mode: Mode,
        pulls: &PullReader<'_>,
        report: &mut Report,
    ) {
        self.hand_writers_at(SystemTime::now(), roots, mode, pulls, report);
    }

    /// The same pass with its age limits measured from `now`.
    pub(super) fn hand_writers_at(
        &self,
        now: SystemTime,
        roots: &[PathBuf],
        mode: Mode,
        pulls: &PullReader<'_>,
        report: &mut Report,
    ) {
        let apply = hand_writer_apply();
        report.dry_run = !apply;
        let config = crate::cargo_pool::cap_config_file()
            .map(|path| path.with_file_name("protected-projects.json"));
        Pass {
            cleanup: self,
            pulls,
            config: config.as_deref(),
            apply,
            allow_local_origins: false,
            now,
        }
        .inspect(roots, mode, report);
    }
}

pub(super) struct Pass<'a> {
    pub(super) cleanup: &'a Cleanup<'a>,
    pub(super) pulls: &'a PullReader<'a>,
    pub(super) config: Option<&'a Path>,
    pub(super) apply: bool,
    pub(super) allow_local_origins: bool,
    /// The time the age limits are measured from.
    pub(super) now: SystemTime,
}

impl Pass<'_> {
    /// Keep detached checkouts and surface branch probe errors while time remains.
    pub(super) fn branch(&self, clone: &Path) -> io::Result<String> {
        checked_branch(clone, self.cleanup.end)
            .or_else(|error| {
                self.cleanup.check_time()?;
                Err(unavailable("checkout branch unavailable", error))
            })?
            .ok_or_else(|| io::Error::other("no checked-out branch"))
    }

    /// Discover direct children, retaining each root and candidate failure.
    pub(super) fn inspect(&self, roots: &[PathBuf], mode: Mode, report: &mut Report) {
        for root in roots {
            if let Err(error) = self.inspect_root(root, mode, report) {
                keep(report, root, error);
            }
        }
    }

    /// Enumerate names without entering any checkout before its pull lookup.
    fn inspect_root(&self, root: &Path, mode: Mode, report: &mut Report) -> io::Result<()> {
        self.cleanup.validate_root(root)?;
        validate_hand_writer_root(root).map_err(root_io)?;
        for entry in fs::read_dir(root).map_err(root_io)? {
            self.cleanup.check_time()?;
            let clone = entry.map_err(root_io)?.path();
            if let Err(error) = self.reap_clone(root, &clone, mode, report) {
                keep(report, &clone, error);
            }
        }
        Ok(())
    }

    /// Reclaim build output and, when asked, finished clones. The scheduled pass takes the output of
    /// any idle clone; the cache-only pass takes Cargo targets of finished clones alone.
    fn reap_clone(
        &self,
        root: &Path,
        clone: &Path,
        mode: Mode,
        report: &mut Report,
    ) -> io::Result<()> {
        reject_protected(clone)?;
        self.cleanup.directory_metadata(root, clone)?;
        if mode == Mode::TargetsOnly && !has_checkout_target(clone) {
            return Ok(());
        }
        if !clone.join(".git").symlink_metadata()?.is_dir() {
            return Err(io::Error::other("not a standalone clone"));
        }
        let proof = CloneProof::new(self, root, clone)?;
        let idle = mode == Mode::ClonesAndTargets;
        let outputs = if idle {
            idle::build_outputs(self.cleanup, clone)?
        } else {
            proof.finished()?;
            checkout_target_paths(clone)
                .map(|(relative, path)| (relative.to_owned(), path))
                .collect()
        };
        for (relative, target) in outputs {
            if let Err(error) = proof.reap(&target, Some(&relative), idle, report) {
                if error
                    .get_ref()
                    .is_some_and(|cause| cause.is::<StatusUnreadable>())
                {
                    keep(report, &target, io::Error::other(error.to_string()));
                    return Err(error);
                }
                keep(report, &target, error);
            }
        }
        if mode == Mode::ClonesAndTargets {
            proof.finished()?;
            proof.reap(clone, None, false, report)?;
        }
        Ok(())
    }
}
