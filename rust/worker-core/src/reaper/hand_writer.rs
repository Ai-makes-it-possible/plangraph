//! Safety proofs for removing hand-launched writer clones and their Cargo caches.
use super::{
    checkout_target_paths, hand_writer_report::AutomaticDetails, has_checkout_target, keep,
    reject_protected, root_io, unavailable, with_cleanup, Cleanup, CleanupBusy, Mode, PullReader,
    Unavailable,
};
use crate::{disk_hygiene::Report, main_target::checked_branch, reap_journal, sweep_facts};
#[path = "hand_writer_git.rs"]
mod git;
#[path = "hand_writer_idle.rs"]
mod idle;
#[path = "hand_writer_proof.rs"]
mod proof;
pub(crate) use idle::{OUTPUT, OUTPUT_HELD};
pub(super) use proof::StatusUnreadable;
use proof::{CloneProof, UnfinishedPull};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read as _},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const ROOTS_ENV: &str = "PLANGRAPH_HAND_WRITER_ROOTS";

/// Retain an unreadable candidate and mark the report failed while the timer proceeds.
fn candidate_unavailable(context: &'static str, source: io::Error) -> io::Error {
    io::Error::new(
        source.kind(),
        Unavailable {
            context,
            source,
            blocks_pass: false,
        },
    )
}

/// Use the same reportable failure for discovery and the final clone proof.
fn pending_output(clone: &Path) -> io::Result<Option<(PathBuf, PathBuf)>> {
    crate::hand_writer_output::pending(clone).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => error,
        _ => candidate_unavailable("parked output unavailable", error),
    })
}

/// Resolve the environment file read by the installed units, even under a custom XDG config.
pub(crate) fn hand_writer_environment(
    home: &Path,
) -> io::Result<impl Fn(&str) -> Option<OsString>> {
    let file = home.join(".config/plangraph/hand-writer-reaper.env");
    let settings = read_settings(&file)
        .map_err(|error| unavailable("hand-writer settings unavailable", error))?;
    Ok(move |key: &str| {
        env::var_os(key).or_else(|| {
            settings
                .iter()
                .rev()
                .find(|(name, _)| name == key)
                .map(|(_, value)| OsString::from(value))
        })
    })
}

/// Treat only an absent file as empty and reject non-regular inputs without blocking.
fn read_settings(path: &Path) -> io::Result<Vec<(String, String)>> {
    let mut file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return match path.symlink_metadata() {
                Err(missing) if missing.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
                Err(other) => Err(other),
                Ok(_) => Err(error),
            };
        }
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(
            "expected a regular hand-writer settings file",
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    crate::remote_steps::parse_env_file(&text).map_err(io::Error::other)
}

/// Parse the configured root list for both cleanup and manual writer builds.
pub(crate) fn hand_writer_roots_with(lookup: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    crate::work_disks::configured_list(lookup(ROOTS_ENV).as_deref()).unwrap_or_default()
}

/// Read the same site root list for maintenance and disk-pressure passes.
pub fn hand_writer_roots() -> io::Result<Vec<PathBuf>> {
    let home = env::var_os("HOME").ok_or_else(|| io::Error::other("HOME unset"))?;
    let lookup = hand_writer_environment(Path::new(&home))?;
    Ok(hand_writer_roots_with(&lookup))
}

/// Retain explicit roots for pressure sampling when the settings file cannot be read.
pub fn hand_writer_roots_for_sampling() -> (Vec<PathBuf>, Option<io::Error>) {
    match hand_writer_roots() {
        Ok(roots) => (roots, None),
        Err(error) => (hand_writer_roots_with(&|key| env::var_os(key)), Some(error)),
    }
}

/// Apply the writer-root exclusion to other cleanup providers and whole-checkout sweeps.
pub fn overlaps_hand_writer_root(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| {
        root.is_absolute()
            && root.parent().is_some()
            && (path.starts_with(root) || root.starts_with(path))
    })
}

/// Admit a real configured parent without following a relocated or redirected root.
pub fn validate_hand_writer_root(path: &Path) -> io::Result<()> {
    reject_protected(path)?;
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
    let roots = hand_writer_roots()?;
    let dry_run = !hand_writer_apply();
    if roots.is_empty() {
        return Ok(Report {
            dry_run,
            ..Report::default()
        });
    }
    match with_cleanup(Duration::from_secs(600), &roots, |cleanup, report| {
        cleanup.hand_writers(&roots, mode, &sweep_facts::origin_branch_pulls, report);
        AutomaticDetails::publish(
            report,
            cleanup.state,
            "hand-writer-reap.json",
            "hand-writer report",
        );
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
            now: SystemTime::now(),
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
        let entries = fs::read_dir(root)
            .map_err(root_io)?
            .map(|entry| entry.map(|entry| entry.path()));
        self.inspect_entries(root, mode, report, entries)
    }

    /// Inspect each discovered clone without hiding failures of the root iterator.
    pub(super) fn inspect_entries(
        &self,
        root: &Path,
        mode: Mode,
        report: &mut Report,
        entries: impl IntoIterator<Item = io::Result<PathBuf>>,
    ) -> io::Result<()> {
        for entry in entries {
            self.cleanup.check_time()?;
            let clone = entry.map_err(root_io)?;
            if let Err(error) = self.reap_clone(root, &clone, mode, report) {
                keep(report, &clone, error);
            }
        }
        Ok(())
    }

    /// Reclaim verified build output, followed by a finished clone when scheduled.
    fn reap_clone(
        &self,
        root: &Path,
        clone: &Path,
        mode: Mode,
        report: &mut Report,
    ) -> io::Result<()> {
        reject_protected(clone)?;
        self.cleanup
            .directory_metadata(root, clone)
            .map_err(|error| {
                if error.raw_os_error().is_some() && error.kind() != io::ErrorKind::NotFound {
                    candidate_unavailable("checkout metadata unreadable", error)
                } else {
                    error
                }
            })?;
        let has_target = has_checkout_target(clone);
        let git = match clone.join(".git").symlink_metadata() {
            Ok(meta) => meta.is_dir(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => {
                return Err(candidate_unavailable(
                    "checkout Git metadata unreadable",
                    error,
                ))
            }
        };
        if !git {
            if mode == Mode::TargetsOnly && !has_target {
                return Ok(());
            }
            return Err(io::Error::other("not a standalone clone"));
        }
        let pending = pending_output(clone)?;
        if mode == Mode::TargetsOnly && !has_target && pending.is_none() {
            return Ok(());
        }
        let proof = CloneProof::new(self, root, clone)?;
        let idle = mode == Mode::ClonesAndTargets;
        if idle {
            proof.hosted()?;
        }
        let unfinished = match proof.finished() {
            Ok(()) => None,
            Err(error)
                if idle
                    && error
                        .get_ref()
                        .is_some_and(|cause| cause.is::<UnfinishedPull>()) =>
            {
                Some(error)
            }
            Err(error) => return Err(error),
        };
        if let Some((original, parked)) = pending {
            if idle || !original.ends_with("node_modules") {
                proof.recover_output(&original, &parked, report)?;
            }
            // A replacement at the original path is evaluated separately on the next pass.
            return Ok(());
        }
        let outputs = if idle {
            idle::build_outputs(self.cleanup, clone)?
        } else {
            checkout_target_paths(clone)
                .map(|(relative, path)| (relative.to_owned(), path))
                .collect()
        };
        for (relative, target) in outputs {
            if let Err(error) =
                proof.reap(&target, Some(&relative), idle, unfinished.is_none(), report)
            {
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
            if let Some(error) = unfinished {
                return Err(error);
            }
            proof.reap(clone, None, false, true, report)?;
        }
        Ok(())
    }
}
