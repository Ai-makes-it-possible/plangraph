//! Scheduled reclamation of idle Cargo output inside a hand-writer clone.
use super::{
    git::origin,
    idle::{require_drive_size, FINISHED_OUTPUT, OUTPUT},
    proof::{project_policy, require_hosted},
    Pass,
};
use crate::{
    cargo_cache::CacheLease,
    cleanup_policy,
    disk_hygiene::{Candidate, FinalProof, HygieneInventory, Report},
    disk_runtime, hand_writer_output,
    main_target::{git_status, git_until, ignored_target, standalone_checkout},
};
use std::{
    cell::Cell,
    fs::OpenOptions,
    io::{self, Read as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
    time::{Instant, UNIX_EPOCH},
};

type ProcessReader<'a> = dyn Fn(Instant, &[PathBuf]) -> io::Result<HygieneInventory> + 'a;

pub(super) struct Scan<'a> {
    roots: &'a [PathBuf],
    read: &'a ProcessReader<'a>,
    rows: io::Result<HygieneInventory>,
    stopped: Cell<bool>,
}

impl<'a> Scan<'a> {
    /// Read the initial inventory before any scheduled removal can proceed.
    pub(super) fn new(
        pass: &Pass<'_>,
        roots: &'a [PathBuf],
        report: &mut Report,
        read: &'a ProcessReader<'a>,
    ) -> Self {
        let scan = Self {
            roots,
            read,
            rows: read(pass.cleanup.end, roots),
            stopped: Cell::new(false),
        };
        if let Ok(rows) = &scan.rows {
            note_unreadable(rows, report);
            if let Err(error) = scan.check_overflow(rows) {
                super::keep(report, &roots[0], error);
            }
        }
        scan
    }

    /// Read the cached reply through the timer's standard process-inventory error.
    fn initial(&self) -> io::Result<&HygieneInventory> {
        self.rows.as_ref().map_err(|error| {
            super::unavailable(
                "process inventory unavailable",
                io::Error::other(error.to_string()),
            )
        })
    }

    /// Preserve the version 1 reply's ownership accounting when arguments overflow.
    fn check_overflow(&self, rows: &HygieneInventory) -> io::Result<()> {
        if rows.argument_overflow {
            self.stopped.set(true);
            return Err(io::Error::other(
                "absolute process arguments exceed inventory limit",
            ));
        }
        Ok(())
    }

    /// Leave non-Cargo output with the legacy policy, even when argument evidence overflowed.
    pub(super) fn inspect(
        &self,
        pass: &Pass<'_>,
        root: &Path,
        clone: &Path,
        pending: Option<&(PathBuf, PathBuf)>,
        report: &mut Report,
    ) -> io::Result<bool> {
        if pending.is_some_and(|(original, _)| original.ends_with("node_modules")) {
            return Ok(false);
        }
        if self.stopped.get() {
            return Ok(true);
        }
        if !self.initial()?.has_argument_scan() {
            return Ok(false);
        }
        for (original, path) in pending
            .into_iter()
            .map(|(original, path)| (original.clone(), path.clone()))
            .chain(
                super::super::checkout_target_paths(clone)
                    .filter(|_| pending.is_none())
                    .map(|(_, path)| (path.clone(), path)),
            )
        {
            match reclaim(pass, root, clone, &original, &path, self, report) {
                Err(error) if !error.get_ref().is_some_and(|cause| cause.is::<Vanished>()) => {
                    super::keep(report, &original, error);
                }
                _ => (),
            }
            if self.stopped.get() {
                break;
            }
        }
        Ok(true)
    }
}

/// Report the largest count observed in the initial or refreshed process inventories.
fn note_unreadable(rows: &HygieneInventory, report: &mut Report) {
    let count = &mut report.automatic.unreadable_own_processes;
    *count = Some(count.unwrap_or(0).max(rows.unreadable_own_count()));
}

/// Fail the pass if the tree or safety evidence could not be read.
fn tree_error(error: io::Error) -> io::Error {
    super::unavailable("cleanup tree unavailable", error)
}

#[derive(Debug, thiserror::Error)]
#[error("Cargo output vanished during inspection")]
struct Vanished;

/// Keep a vanished candidate distinct from an unavailable probe.
fn candidate_error(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::NotFound {
        io::Error::new(io::ErrorKind::NotFound, Vanished)
    } else {
        tree_error(error)
    }
}

/// A changed walk can be skipped when a measured name is gone and the rest remain readable.
fn changed_tree(
    proof: &FinalProof,
    original: &Path,
    location: &Path,
    identity: (u64, u64),
    end: Instant,
    message: &'static str,
) -> io::Error {
    let changed = || tree_error(io::Error::other(message));
    if Instant::now() >= end {
        return tree_error(io::ErrorKind::TimedOut.into());
    }
    match location.symlink_metadata() {
        Ok(meta) if meta.is_dir() && (meta.dev(), meta.ino()) == identity => (),
        Ok(_) => return changed(),
        Err(error) => return candidate_error(error),
    }
    let mut missing = false;
    for path in proof.measured_paths() {
        if Instant::now() >= end {
            return tree_error(io::ErrorKind::TimedOut.into());
        }
        let relocated;
        let path = if path == original {
            continue;
        } else if original == location {
            path
        } else {
            relocated = location.join(path.strip_prefix(original).expect("measured below root"));
            &relocated
        };
        match path.symlink_metadata() {
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => missing = true,
            Err(error) => return tree_error(error),
        }
    }
    if missing {
        candidate_error(io::ErrorKind::NotFound.into())
    } else {
        changed()
    }
}

/// Keep regular safety refusals distinct from filesystem errors at the candidate boundary.
fn filesystem_error(error: io::Error) -> io::Error {
    if let Some(parked) = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<hand_writer_output::ParkedOutput>())
    {
        if let Some(cause) = parked
            .reason
            .get_ref()
            .and_then(|reason| reason.downcast_ref::<super::super::Unavailable>())
        {
            return super::unavailable(cause.context, error);
        }
        if parked.reason.raw_os_error().is_some()
            || parked
                .restore_error
                .as_ref()
                .is_some_and(|restore| restore.kind() != io::ErrorKind::AlreadyExists)
        {
            return tree_error(error);
        }
    }
    if error.raw_os_error().is_some()
        || error.kind() == io::ErrorKind::TimedOut
        || error
            .to_string()
            .starts_with(cleanup_policy::JOURNAL_FAILED)
    {
        tree_error(error)
    } else {
        error
    }
}

/// A candidate that vanished during the walk leaves nothing to remove; any other refusal stays one.
pub(super) fn walked<T>(result: Result<T, &'static str>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err("vanished") => Ok(None),
        Err(reason) => Err(walk_error(reason)),
    }
}

/// A completed candidate walk reports refusal reasons separately from I/O failures.
fn walk_error(reason: &'static str) -> io::Error {
    match reason {
        "probe_unavailable" => tree_error(io::Error::other(reason)),
        "protected_project" => cleanup_policy::protected(),
        "young" => io::Error::other("changed too recently"),
        "leased" => io::Error::other("Cargo target is leased"),
        _ => io::Error::other("unsafe Cargo output"),
    }
}

/// Verify Cargo's identifying tag line, keeping a missing or non-regular tag ineligible.
fn cargo_tag(path: &Path) -> io::Result<bool> {
    let tag = path.join("CACHEDIR.TAG");
    let meta = match tag.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(tree_error(error)),
    };
    if !meta.is_file() || meta.len() > 1 << 20 {
        return Ok(false);
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(tag)
        .map_err(candidate_error)?;
    if !file.metadata().map_err(tree_error)?.is_file() {
        return Ok(false);
    }
    let mut data = Vec::new();
    file.take(1 << 20)
        .read_to_end(&mut data)
        .map_err(tree_error)?;
    Ok(
        data.split(|&byte| byte == b'\n').next() == Some(crate::shared_target::CACHEDIR_SIGNATURE)
            && data
                .split(|&byte| byte == b'\n')
                .any(|line| line == b"# This file is a cache directory tag created by cargo."),
    )
}

/// Authenticate Git's checkout and preserve the original ignore boundary after parking.
fn check_git(pass: &Pass<'_>, clone: &Path, original: &Path, parked: bool) -> io::Result<()> {
    let end = pass.cleanup.end;
    let git_error = |error| super::unavailable("Cargo output Git proof unavailable", error);
    if !pass.allow_local_origins {
        require_hosted(clone, &origin(clone, end)?)?;
    }
    if !standalone_checkout(clone, end).map_err(git_error)? {
        return Err(io::Error::other("clone owns or uses another checkout"));
    }
    let relative = original.strip_prefix(clone).map_err(io::Error::other)?;
    let relative = relative
        .to_str()
        .ok_or_else(|| io::Error::other("invalid Cargo output path"))?;
    let tracked = git_until(
        clone,
        &[
            "--literal-pathspecs",
            "ls-files",
            "--cached",
            "--",
            relative,
        ],
        end,
    )
    .map_err(git_error)?;
    let ignored = if parked {
        let relative = format!("{relative}/");
        let status = git_status(
            clone,
            &["check-ignore", "--no-index", "--quiet", "--", &relative],
            end,
            None,
        )
        .map_err(git_error)?
        .status;
        match status.code() {
            Some(0) => true,
            Some(1) => false,
            _ => {
                return Err(git_error(io::Error::other(format!(
                    "git check-ignore: {status}"
                ))))
            }
        }
    } else {
        ignored_target(clone, relative, end).map_err(git_error)?
    };
    if !ignored || !tracked.is_empty() {
        return Err(io::Error::other(
            "target contains tracked or non-ignored files",
        ));
    }
    Ok(())
}

/// Take the same nonblocking locks as drive pressure and keep the descriptors through unlink.
fn build_locks(proof: &FinalProof) -> io::Result<Vec<CacheLease>> {
    proof
        .measured_paths()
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
                .open(path)
                .map_err(candidate_error)?;
            if !file.metadata().map_err(tree_error)?.is_file() {
                return Err(io::Error::other("build lock is not a regular file"));
            }
            CacheLease::try_exclusive_file(file)
                .map_err(tree_error)?
                .ok_or_else(|| io::Error::other("Cargo target is leased"))
        })
        .collect()
}

/// Test only the output scope, including its former name while that name remains vacant.
fn check_processes(rows: &HygieneInventory, original: &Path, path: &Path) -> io::Result<()> {
    if !rows.usable_argument_scan() {
        return Err(super::unavailable(
            "process inventory unavailable",
            rows.hand_writer_inventory_error(),
        ));
    }
    let old_scope = if original != path {
        match original.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => return Err(tree_error(error)),
            Ok(_) => false,
        }
    } else {
        false
    };
    if rows.argument_scan_blocks(path) || (old_scope && rows.argument_scan_blocks(original)) {
        return Err(io::Error::other("in use by a live process"));
    }
    Ok(())
}

/// Measure under the checkout lease and revalidate the parked inode before unlink.
fn reclaim(
    pass: &Pass<'_>,
    root: &Path,
    clone: &Path,
    original: &Path,
    path: &Path,
    scan: &Scan<'_>,
    report: &mut Report,
) -> io::Result<()> {
    let cleanup = pass.cleanup;
    let recovery = path != original;
    match cleanup.directory_metadata(root, path) {
        // A regular file at an intermediate component leaves no candidate to inspect.
        Err(error) if !recovery && error.kind() == io::ErrorKind::NotADirectory => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(match path.symlink_metadata() {
                Err(missing) if missing.kind() == io::ErrorKind::NotFound => {
                    candidate_error(missing)
                }
                _ => filesystem_error(error),
            });
        }
        result => result.map_err(filesystem_error)?,
    };
    cleanup.check_ownership(clone)?;
    let policy = project_policy(pass)?;
    let end = Some(cleanup.end);
    policy
        .check_relocated(original, path, Some(clone), end)
        .map_err(filesystem_error)?;
    require_drive_size(disk_runtime::disk_space(clone))?;
    let device = path.symlink_metadata().map_err(candidate_error)?.dev();
    let held = crate::disk_pressure::held_below_limit(cleanup.state, device).map_err(tree_error)?;
    let cutoff = pass.now - if held { OUTPUT } else { FINISHED_OUTPUT };
    let cutoff_since_epoch = cutoff
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let mut item =
        Candidate::new(path.to_path_buf(), root.to_path_buf(), cutoff).map_err(candidate_error)?;
    let identity = item.identity;
    item.hand_writer = true;
    item.lease_root = original.to_path_buf();
    let deleting = recovery
        && hand_writer_output::deletion_started(clone, original, identity).map_err(tree_error)?;
    if !deleting && !cargo_tag(path)? {
        return Err(io::Error::other("missing or invalid Cargo cache tag"));
    }
    check_git(pass, clone, original, recovery)?;
    check_processes(scan.initial()?, original, path)?;

    let Some(mut proof) = walked(if deleting {
        FinalProof::begin_pressure(item)
    } else {
        FinalProof::begin(item)
    })?
    else {
        return Ok(());
    };
    match walked(proof.advance(|| cleanup.check_time().is_ok()))? {
        Some(true) => {}
        Some(false) => return Err(tree_error(io::ErrorKind::TimedOut.into())),
        None => return Ok(()),
    }
    // The walk checks mtime. A restored archive can have old mtimes and recent ctimes.
    // Inspect before parking, since renaming changes the root ctime.
    for entry in proof.measured_paths() {
        cleanup.check_time()?;
        let meta = match entry.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(tree_error(error)),
        };
        if !deleting
            && u64::try_from(meta.ctime()).is_ok_and(|seconds| {
                (seconds, meta.ctime_nsec())
                    >= (
                        cutoff_since_epoch.as_secs(),
                        i64::from(cutoff_since_epoch.subsec_nanos()),
                    )
            })
        {
            return Err(walk_error("young"));
        }
        if entry
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| policy.protects_project_name(name))
            && meta.is_dir()
        {
            return Err(cleanup_policy::protected());
        }
    }
    let locks = build_locks(&proof)?;
    let mut refresh = |location: &Path| {
        // The original name is vacant while the output is parked: an argument into it still counts.
        let mut roots = scan.roots.to_vec();
        roots.push(original.to_path_buf());
        let fresh = (scan.read)(cleanup.end, &roots)
            .map_err(|error| super::unavailable("process inventory unavailable", error))?;
        note_unreadable(&fresh, report);
        scan.check_overflow(&fresh)?;
        check_processes(&fresh, original, location)
    };
    disk_runtime::with_cleanup_fds(locks.iter().map(CacheLease::file), || {
        refresh(path)?;
        if !proof.unchanged(cleanup.end) {
            return Err(changed_tree(
                &proof,
                path,
                path,
                identity,
                cleanup.end,
                "Cargo output changed during inspection",
            ));
        }
        if !deleting && !cargo_tag(path)? {
            return Err(io::Error::other("missing or invalid Cargo cache tag"));
        }
        if pass.apply {
            cleanup_policy::remove_until(
                original,
                Some(clone),
                Some(cleanup.state),
                "idle-cargo-output",
                end,
                || {
                    hand_writer_output::reclaim(
                        clone,
                        original,
                        identity,
                        recovery,
                        end,
                        || {
                            check_git(pass, clone, original, false)?;
                            cleanup.refresh_ownership(clone)
                        },
                        |parked| {
                            cleanup.refresh_ownership(clone)?;
                            check_git(pass, clone, original, true)?;
                            refresh(parked)?;
                            if !proof.unchanged_after_rename(parked, cleanup.end) {
                                return Err(changed_tree(
                                    &proof,
                                    path,
                                    parked,
                                    identity,
                                    cleanup.end,
                                    "parked Cargo output changed during inspection",
                                ));
                            }
                            cleanup.refresh_ownership(clone)
                        },
                    )
                },
            )
            .map_err(filesystem_error)?;
        }
        Ok(())
    })?;
    report.automatic_removal(path, proof.measured_output().1, pass.apply);
    Ok(())
}
