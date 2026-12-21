//! Shared directory, process and unlink gates for automatic cleanup.
use crate::{
    cargo_cache, cargo_pool_trim, cleanup_policy,
    disk_hygiene::{Guards, Report},
    disk_runtime,
    main_target::GitMarkers,
    reap_journal,
    sweep_facts::{self, Pull, UnitRef},
};
use std::{
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[path = "hand_writer.rs"]
mod hand_writer;
#[cfg(test)]
#[path = "automatic_tests.rs"]
mod tests;

pub use hand_writer::{
    hand_writer_apply, hand_writer_roots, reap_hand_writers, validate_hand_writer_root,
};

const CARGO_TARGETS: &[&str] = &["target", "rust/target", "rust/worker/target"];
type PullReader<'a> = dyn Fn(&Path, &str, &[u8]) -> io::Result<Vec<Pull>> + 'a;

/// Limit a pressure-triggered pass to cache directories.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ClonesAndTargets,
    TargetsOnly,
}

#[derive(Debug, thiserror::Error)]
#[error("another automatic cleanup is running")]
struct CleanupBusy;

/// Skip external probes when all standard cache locations are absent.
pub(crate) fn has_checkout_target(checkout: &Path) -> bool {
    checkout_target_paths(checkout).next().is_some()
}

/// Keep probe failures visible by skipping only confirmed absent paths.
fn checkout_target_paths(checkout: &Path) -> impl Iterator<Item = (&'static str, PathBuf)> + '_ {
    CARGO_TARGETS.iter().filter_map(|&relative| {
        let path = checkout.join(relative);
        (!path
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound))
        .then_some((relative, path))
    })
}

/// Serialize concurrent sweeps and load the site's existing pin, run and unit evidence.
pub(crate) fn with_cleanup(
    budget: Duration,
    inspect: impl FnOnce(&Cleanup<'_>, &mut Report),
) -> io::Result<Report> {
    let end = Instant::now() + budget;
    let state = cleanup_policy::site_state()?;
    crate::run::record_io::ensure_private_dir(&state)?;
    let _lock = crate::lockfile::try_lock(&state.join("automatic-reap.lock"))
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, CleanupBusy))?;
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME unset"))?;
    let pins = env::var_os("PG_PINS")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/pins.json"));
    let cleanup = Cleanup {
        state: &state,
        guards: Guards::load(&pins, &state)?,
        units: sweep_facts::unit_file_refs(&sweep_facts::systemd_user_dir()?, &home)?,
        end,
        in_use: &|path, end| {
            let inventory = disk_runtime::hygiene_references(end)?.require_complete()?;
            if inventory.cwds.is_empty() {
                return Err(io::Error::other(
                    "empty process inventory (no working directories)",
                ));
            }
            Ok(inventory.blocks(path))
        },
    };
    let mut report = Report::default();
    inspect(&cleanup, &mut report);
    Ok(report)
}

pub(crate) struct Cleanup<'a> {
    pub(crate) state: &'a Path,
    pub(crate) guards: Guards,
    pub(crate) units: Vec<UnitRef>,
    pub(crate) end: Instant,
    pub(crate) in_use: &'a dyn Fn(&Path, Instant) -> io::Result<bool>,
}

impl Cleanup<'_> {
    /// Accept an explicitly configured canonical root, never a filesystem root.
    pub(crate) fn root(&self, path: &Path) -> io::Result<()> {
        self.validate_root(path)?;
        if load_policy()?.protects_path(path) {
            return Err(cleanup_policy::protected());
        }
        reap_journal::directory(path).map(drop).map_err(root_io)
    }

    /// Validate the name and boundary before discovery or site policy probes.
    fn validate_root(&self, path: &Path) -> io::Result<()> {
        self.check_time()?;
        reject_protected(path)?;
        if !path.is_absolute() || path.parent().is_none() {
            return Err(io::Error::other("invalid cleanup root"));
        }
        Ok(())
    }

    /// Check the owned, real directory and reject mounts anywhere in the deletion scope.
    fn directory_metadata(&self, root: &Path, path: &Path) -> io::Result<fs::Metadata> {
        self.check_time()?;
        let meta = fs::symlink_metadata(path)?;
        if path == root || !path.starts_with(root) || !meta.is_dir() || path.canonicalize()? != path
        {
            return Err(io::Error::other(
                "not a plain directory within the cleanup root",
            ));
        }
        if !crate::private_targets::owned(path)? {
            return Err(io::Error::other(
                "directory is not owned by the cleanup user",
            ));
        }
        cargo_pool_trim::mount_guard(root, path)?;
        Ok(meta)
    }

    /// Prevent an expired inspection from reaching a mutation.
    pub(crate) fn check_time(&self) -> io::Result<()> {
        if Instant::now() >= self.end {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "cleanup budget exhausted",
            ));
        }
        Ok(())
    }

    /// Protect paths referenced by local state, user units, or a live process.
    fn check_use(&self, path: &Path) -> io::Result<()> {
        self.check_time()?;
        if self.guards.protects(path)
            || !sweep_facts::unit_names(&self.units, path, path).is_empty()
        {
            return Err(io::Error::other(
                "pinned or referenced by a run or user unit",
            ));
        }
        if (self.in_use)(path, self.end)
            .map_err(|error| unavailable("process inventory unavailable", error))?
        {
            return Err(io::Error::other("in use by a live process"));
        }
        self.check_time()
    }

    /// Walk without following symlinks and count blocks only when the caller has authorized it.
    fn walk(
        &self,
        path: &Path,
        own_git: Option<&Path>,
        policy: &cleanup_policy::Policy,
        measure: bool,
    ) -> io::Result<u64> {
        let unreadable = |error: io::Error| match error.kind() {
            io::ErrorKind::NotFound => error,
            _ => unavailable("cleanup tree unavailable", error),
        };
        let mut pending = vec![path.to_path_buf()];
        let mut bytes = 0u64;
        while let Some(directory) = pending.pop() {
            self.check_time()?;
            let mut markers = GitMarkers::default();
            for entry in fs::read_dir(&directory).map_err(unreadable)? {
                self.check_time()?;
                let entry = entry.map_err(unreadable)?;
                let path = entry.path();
                let name = entry.file_name();
                let meta = fs::symlink_metadata(&path).map_err(unreadable)?;
                if cleanup_policy::Policy::contains_reserved_project_name(&name.to_string_lossy())
                    || (meta.is_dir()
                        && name
                            .to_str()
                            .is_some_and(|name| policy.protects_project_name(name)))
                {
                    return Err(cleanup_policy::protected());
                }
                if own_git != Some(path.as_path()) {
                    markers.observe(&name, meta.file_type());
                }
                if meta.is_dir() {
                    pending.push(path);
                } else if measure && meta.is_file() && meta.nlink() == 1 {
                    bytes = bytes.saturating_add(meta.blocks().saturating_mul(512));
                }
            }
            if own_git != Some(directory.as_path()) && markers.is_repository() {
                return Err(io::Error::other("nested Git repository"));
            }
        }
        Ok(bytes)
    }

    /// Reclaim the standard in-checkout targets that Git treats entirely as ignored output.
    pub(crate) fn checkout_targets(
        &self,
        checkout: &Path,
        repo: &Path,
        authorize: impl Fn() -> io::Result<()>,
        report: &mut Report,
    ) {
        for (relative, path) in checkout_target_paths(checkout) {
            let check = || {
                authorize()?;
                if !crate::main_target::ignored_target(checkout, relative, self.end)? {
                    return Err(io::Error::other(
                        "target contains tracked or non-ignored files",
                    ));
                }
                Ok(())
            };
            if let Err(error) = self.target(checkout, &path, repo, None, check, report) {
                keep(report, &path, error);
            }
        }
    }

    /// Remove a tagged cache and any managed lease receipt while holding the builder's lock.
    pub(crate) fn target(
        &self,
        root: &Path,
        path: &Path,
        repo: &Path,
        receipt: Option<&Path>,
        authorize: impl Fn() -> io::Result<()>,
        report: &mut Report,
    ) -> io::Result<()> {
        reject_protected(path)?;
        let meta = self.directory_metadata(root, path)?;
        let policy = load_policy()?;
        policy.check(path, None)?;
        if !crate::private_targets::has_cache_tag(path) {
            return Err(io::Error::other("missing or invalid Cargo cache tag"));
        }
        let _lease = target_lease(path, receipt.is_some())?;
        let bytes = self.walk(path, None, &policy, true)?;
        let removed = self.remove(
            root,
            path,
            repo,
            &meta,
            bytes,
            (true, "finished-cargo-target"),
            || {
                load_policy()?.check(path, None)?;
                if !crate::private_targets::has_cache_tag(path) {
                    return Err(io::Error::other("Cargo cache marker changed"));
                }
                authorize()
            },
            report,
        )?;
        if let Some(receipt) = receipt.filter(|_| removed) {
            if let Err(error) = fs::remove_file(receipt) {
                if error.kind() != io::ErrorKind::NotFound {
                    keep(report, receipt, error);
                }
            }
        }
        Ok(())
    }

    /// Refresh process evidence and caller-specific authority at the journaled unlink boundary.
    #[allow(clippy::too_many_arguments)]
    fn remove(
        &self,
        root: &Path,
        path: &Path,
        repo: &Path,
        meta: &fs::Metadata,
        bytes: u64,
        (apply, rule): (bool, &str),
        confirm: impl FnOnce() -> io::Result<()>,
        report: &mut Report,
    ) -> io::Result<bool> {
        let identity = crate::main_target::file_identity(meta);
        let check_identity = || {
            let current = self.directory_metadata(root, path)?;
            if crate::main_target::file_identity(&current) != identity {
                return Err(io::Error::other("cleanup directory changed"));
            }
            Ok(())
        };
        let mut proof = Ok(());
        let removed = cargo_pool_trim::remove_guarded_if(
            root,
            path,
            apply,
            (Some(repo), Some(self.state), rule),
            |resolved| {
                proof = (|| {
                    if resolved != path {
                        return Err(io::Error::other("cleanup directory changed"));
                    }
                    check_identity()?;
                    self.check_use(path)?;
                    confirm()?;
                    check_identity()?;
                    self.check_time()
                })();
                proof.is_ok()
            },
        )?;
        proof?;
        if removed {
            let (verb, credit) = if apply {
                report.freed_bytes = report.freed_bytes.saturating_add(bytes);
                ("removed", bytes)
            } else {
                ("would remove", report.projected.project(path, bytes))
            };
            report
                .actions
                .push(format!("{verb} {} bytes={credit}", path.display()));
        }
        Ok(removed)
    }
}

/// Share the builder lease for configured targets and require it for managed receipts.
fn target_lease(path: &Path, required: bool) -> io::Result<Option<cargo_cache::CacheLease>> {
    match cargo_cache::lease_lock_path(path)?.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !required => Ok(None),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(Some(
            cargo_cache::try_mounted_lease(path, true)?
                .ok_or_else(|| io::Error::other("Cargo target is leased"))?,
        )),
    }
}

/// Honor the substring protection on both lookup paths and the contents of a removal tree.
fn reject_protected(path: &Path) -> io::Result<()> {
    if cleanup_policy::Policy::contains_reserved_project_name(&path.to_string_lossy()) {
        return Err(cleanup_policy::protected());
    }
    Ok(())
}

/// Only filesystem errors other than missing roots can hide candidates.
fn root_io(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::NotFound || error.raw_os_error().is_none() {
        error
    } else {
        unavailable("cleanup root unavailable", error)
    }
}

/// An unreadable project configuration is unavailable safety authority.
fn load_policy() -> io::Result<cleanup_policy::Policy> {
    cleanup_policy::Policy::load()
        .map_err(|error| unavailable("project protection unavailable", error))
}

/// Keep untrusted command errors and filenames on one escaped log line through JSON serialization.
pub(crate) fn keep(report: &mut Report, path: &Path, error: io::Error) {
    let reason = format!("{}: {error}", path.display());
    if error
        .get_ref()
        .is_some_and(|cause| cause.is::<Unavailable>())
    {
        report.error.get_or_insert_with(|| reason.clone());
    }
    report.skipped.push(reason);
}

#[derive(Debug, thiserror::Error)]
#[error("{context}: {source}")]
struct Unavailable {
    context: &'static str,
    source: io::Error,
}

/// Retain a path and mark the pass failed when its safety authority cannot be read.
fn unavailable(context: &'static str, source: io::Error) -> io::Error {
    io::Error::new(source.kind(), Unavailable { context, source })
}
