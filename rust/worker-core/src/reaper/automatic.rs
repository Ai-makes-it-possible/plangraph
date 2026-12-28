//! Shared directory, process and unlink gates for automatic cleanup.
use crate::{
    cargo_cache, cargo_pool_trim, cleanup_policy,
    disk_hygiene::{Guards, Report},
    disk_runtime, reap_journal,
    sweep_facts::{self, Pull, UnitRef},
};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

#[path = "hand_writer.rs"]
mod hand_writer;
#[path = "hand_writer_report.rs"]
mod hand_writer_report;
#[path = "automatic_walk.rs"]
mod walk;
pub use hand_writer_report::{hand_writer_summary, AutomaticDetails};
#[cfg(test)]
#[path = "automatic_tests.rs"]
mod tests;

pub(crate) use hand_writer::{
    cargo_cutoff, hand_writer_environment, hand_writer_roots_with, hosted_writer_origin,
    require_cargo_age, OUTPUT, OUTPUT_HELD,
};
pub use hand_writer::{
    hand_writer_apply, hand_writer_roots, hand_writer_roots_for_sampling,
    overlaps_hand_writer_root, reap_hand_writers, validate_hand_writer_root,
};

pub(crate) const CARGO_TARGETS: &[&str] = &["target", "rust/target", "rust/worker/target"];
type PullReader<'a> = dyn Fn(&Path, &str, &[u8]) -> io::Result<Vec<Pull>> + 'a;
type CargoInventory<'a> = dyn Fn(Instant) -> io::Result<crate::disk_hygiene::HygieneInventory> + 'a;
type GuardRefresh<'a> = dyn Fn(&Path) -> io::Result<bool> + 'a;

/// Limit a pressure-triggered pass to cache directories.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ClonesAndTargets,
    TargetsOnly,
}

#[derive(Debug, thiserror::Error)]
#[error("another automatic cleanup is running")]
struct CleanupBusy;

#[derive(Clone, Copy)]
enum OutputRemoval<'a> {
    Checkout(&'a Path),
    Cargo(&'a Path, SystemTime),
}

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
    roots: &[PathBuf],
    inspect: impl FnOnce(&Cleanup<'_>, &mut Report),
) -> io::Result<Report> {
    let in_use = |path: &Path, end| process_use(path, end, overlaps_hand_writer_root(path, roots));
    with_cleanup_using(budget, &in_use, inspect)
}

/// Check the usual live references and require full owner evidence for hand-writer output.
fn process_use(path: &Path, end: Instant, hand_writer: bool) -> io::Result<bool> {
    let inventory = disk_runtime::hygiene_references(end)?;
    if hand_writer {
        return match inventory.hand_writer_blocking_reason(path, Path::new(""), &[]) {
            Some("process_inventory_unreadable") => Err(inventory.hand_writer_inventory_error()),
            reason => Ok(reason.is_some()),
        };
    }
    if inventory.working_directories().next().is_none() {
        return Err(io::Error::other(
            "empty process inventory (no working directories)",
        ));
    }
    Ok(inventory.blocks(path))
}

/// Read ownership from the site and refresh it at unlink using the caller's process probe.
fn with_cleanup_using(
    budget: Duration,
    in_use: &dyn Fn(&Path, Instant) -> io::Result<bool>,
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
    let units = sweep_facts::systemd_user_dir()?;
    let refresh = |path: &Path| -> io::Result<bool> {
        let guards = Guards::load(&pins, &state)?;
        let units = sweep_facts::unit_file_refs(&units, &home)?;
        Ok(guards.protects(path) || !sweep_facts::unit_names(&units, path, path).is_empty())
    };
    let cleanup = Cleanup {
        state: &state,
        guards: Guards::load(&pins, &state)?,
        units: sweep_facts::unit_file_refs(&units, &home)?,
        refresh_guards: Some(&refresh),
        end,
        in_use,
        cargo_inventory: Some(&disk_runtime::hygiene_cleanup_references),
    };
    let mut report = Report::default();
    inspect(&cleanup, &mut report);
    Ok(report)
}

pub(crate) struct Cleanup<'a> {
    pub(crate) state: &'a Path,
    pub(crate) guards: Guards,
    pub(crate) units: Vec<UnitRef>,
    pub(crate) refresh_guards: Option<&'a GuardRefresh<'a>>,
    pub(crate) end: Instant,
    pub(crate) in_use: &'a dyn Fn(&Path, Instant) -> io::Result<bool>,
    pub(crate) cargo_inventory: Option<&'a CargoInventory<'a>>,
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
        self.check_ownership(path)?;
        if (self.in_use)(path, self.end)
            .map_err(|error| unavailable("process inventory unavailable", error))?
        {
            return Err(io::Error::other("in use by a live process"));
        }
        self.check_time()
    }

    /// Check retained site pins, run ownership and user unit references.
    fn check_ownership(&self, path: &Path) -> io::Result<()> {
        self.check_time()?;
        if self.guards.protects(path)
            || !sweep_facts::unit_names(&self.units, path, path).is_empty()
        {
            return Err(io::Error::other(
                "pinned or referenced by a run or user unit",
            ));
        }
        Ok(())
    }

    /// Refresh run, unit and pin ownership immediately before an applied unlink.
    fn refresh_ownership(&self, path: &Path) -> io::Result<()> {
        self.check_time()?;
        if let Some(refresh) = self.refresh_guards {
            if refresh(path)
                .map_err(|error| unavailable("run and pin inventory unavailable", error))?
            {
                return Err(io::Error::other(
                    "pinned or referenced by a run or user unit",
                ));
            }
        }
        Ok(())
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
        let bytes = self.walk(path, &policy, true)?;
        let removed = self.remove(
            root,
            path,
            repo,
            &meta,
            bytes,
            (true, "finished-cargo-target", None),
            || {
                load_policy()?.check(path, None)?;
                if !crate::private_targets::has_cache_tag(path) {
                    return Err(io::Error::other("Cargo cache marker changed"));
                }
                authorize()?;
                Ok(Vec::new())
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
        (apply, rule, output): (bool, &str, Option<OutputRemoval<'_>>),
        confirm: impl FnOnce() -> io::Result<Vec<crate::cargo_cache::CacheLease>>,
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
        let removed = if let Some(output) = output {
            let (original, cutoff) = match output {
                OutputRemoval::Checkout(original) => (original, None),
                OutputRemoval::Cargo(original, cutoff) => (original, Some(cutoff)),
            };
            let check_processes = |location: &Path, report: &mut Report| {
                let Some(cutoff) = cutoff else {
                    return self.check_use(repo);
                };
                if location != original {
                    hand_writer::require_cargo_age(location, cutoff, self.end)?;
                }
                let Some(inventory) = self.cargo_inventory else {
                    return self.check_use(location);
                };
                let rows = inventory(self.end)
                    .map_err(|error| unavailable("process inventory unavailable", error))?;
                report
                    .automatic
                    .unreadable
                    .extend(rows.unreadable_processes.keys().cloned());
                if rows.parked_output_block(location, original)?.is_some() {
                    return Err(io::Error::other("in use by a live process"));
                }
                Ok(())
            };
            check_identity()?;
            if cutoff.is_some() {
                self.check_ownership(repo)?;
            }
            if original == path {
                if cutoff.is_some() {
                    check_processes(path, report)?;
                } else {
                    self.check_use(path)?;
                }
            }
            let leases = confirm()?;
            if apply {
                self.refresh_ownership(repo)?;
            }
            check_identity()?;
            self.check_time()?;
            if apply {
                cleanup_policy::remove_until(
                    original,
                    Some(repo),
                    Some(self.state),
                    rule,
                    Some(self.end),
                    || {
                        disk_runtime::with_cleanup_fds(
                            leases.iter().map(crate::cargo_cache::CacheLease::file),
                            || {
                                crate::hand_writer_output::reclaim(
                                    repo,
                                    original,
                                    identity,
                                    original != path,
                                    Some(self.end),
                                    || Ok(()),
                                    |parked| check_processes(parked, report),
                                )
                            },
                        )
                    },
                )?;
            } else {
                check_processes(path, report)?;
                let policy = cleanup_policy::Policy::load()?;
                if original == path {
                    policy.check_until(original, Some(repo), Some(self.end))?;
                } else {
                    policy.check_relocated(original, path, Some(repo), Some(self.end))?;
                }
            }
            true
        } else {
            let mut proof = Ok(());
            let mut leases = Vec::new();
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
                        leases = confirm()?;
                        if apply {
                            self.refresh_ownership(path)?;
                        }
                        check_identity()?;
                        self.check_time()
                    })();
                    proof.is_ok()
                },
            )?;
            proof?;
            removed
        };
        if removed {
            let (verb, credit) = if apply {
                report.freed_bytes = report.freed_bytes.saturating_add(bytes);
                ("removed", bytes)
            } else {
                ("would remove", report.projected.project(path, bytes))
            };
            report.automatic.removed.push(hand_writer_report::Removal {
                path: path.to_string_lossy().into_owned(),
                bytes: credit,
            });
            report
                .actions
                .push(format!("{verb} {} bytes={credit}", path.display()));
        }
        Ok(removed)
    }
}

/// Share the builder lease for configured targets and require it for managed receipts.
fn target_lease(path: &Path, required: bool) -> io::Result<Option<cargo_cache::CacheLease>> {
    if !required {
        return cargo_cache::try_existing_exclusive_lease(path);
    }
    cargo_cache::try_mounted_lease(path, true)?
        .map(Some)
        .ok_or_else(|| io::Error::other("Cargo target is leased"))
}

/// Honor the substring protection on both lookup paths and the contents of a removal tree.
pub(crate) fn reject_protected(path: &Path) -> io::Result<()> {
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
    *report
        .automatic
        .kept_counts
        .entry(hand_writer_report::keep_reason(&error))
        .or_default() += 1;
    let mut reason = format!("{}: {error}", path.display());
    if let Some(authority) = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<Unavailable>())
    {
        if let Some(failure) = authority
            .source
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<sweep_facts::PullLookupFailure>())
        {
            report.automatic.pull_lookup_failures.insert(failure.0);
            reason = format!("{}: PR evidence missing", path.display());
            report
                .error
                .get_or_insert_with(|| "hand-writer PR evidence missing".into());
        } else {
            report.error.get_or_insert_with(|| reason.clone());
        }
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
