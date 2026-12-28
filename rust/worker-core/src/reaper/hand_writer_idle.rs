//! How long a clone has been unchanged, and which of its folders are rebuildable output.
use super::super::{Cleanup, OutputRemoval};
use super::{
    git::checkout_leases,
    proof::{output_policy, StatusUnreadable},
    unavailable, Pass,
};
use crate::{disk_hygiene::Report, disk_pressure, sweep_facts};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Build output of a clone leaves after this long without a change.
pub(crate) const OUTPUT: Duration = Duration::from_secs(2 * 3600);
/// The same while the clone's disk is at or below its hold line.
pub(crate) const OUTPUT_HELD: Duration = Duration::from_secs(15 * 60);
/// Finished checkouts get a longer window before a scheduled output removal.
const FINISHED_OUTPUT: Duration = Duration::from_secs(6 * 3600);
/// The clone itself stays this long.
const CLONE: Duration = Duration::from_secs(48 * 3600);

/// The relative path of an ignored `node_modules` folder named by one status row.
pub(super) fn ignored_modules(row: &[u8]) -> Option<&str> {
    let path = row.strip_prefix(b"!! ")?.strip_suffix(b"/")?;
    let path = std::str::from_utf8(path).ok()?;
    (path == "node_modules" || path.ends_with("/node_modules")).then_some(path)
}

/// Discover ignored `node_modules` folders through the source-aware policy.
pub(super) fn node_modules(
    cleanup: &Cleanup<'_>,
    clone: &Path,
) -> io::Result<Vec<(String, PathBuf)>> {
    let status = sweep_facts::checkout_status(clone, cleanup.end)
        .map_err(|error| io::Error::other(StatusUnreadable(error)))?;
    Ok(status
        .split(|&byte| byte == 0)
        .filter_map(ignored_modules)
        .map(|relative| (relative.to_owned(), clone.join(relative)))
        .collect())
}

impl Pass<'_> {
    /// Reclaim old Cargo output after verifying the checkout and the original ignore rule.
    pub(super) fn reclaim_idle_cargo(
        &self,
        (root, clone): (&Path, &Path),
        original: &Path,
        path: &Path,
        report: &mut Report,
    ) -> io::Result<()> {
        let cleanup = self.cleanup;
        let check_cache = || {
            if !self.allow_local_origins {
                super::hosted_writer_origin(clone, cleanup.end)?;
            }
            if !crate::main_target::standalone_checkout(clone, cleanup.end)? {
                return Err(io::Error::other("clone owns or uses another checkout"));
            }
            if !crate::main_target::ignored_cargo_output(clone, original, path, cleanup.end)? {
                return Err(io::Error::other(
                    "target contains tracked or non-ignored files",
                ));
            }
            Ok(())
        };
        check_cache()?;
        let meta = cleanup.directory_metadata(root, path)?;
        require_drive_size(crate::disk_runtime::disk_space(clone))?;
        let under_pressure = disk_pressure::held_below_limit(cleanup.state, meta.dev())?;
        let cutoff = cargo_cutoff(self.now, under_pressure);
        let policy = output_policy(self, clone, original)?;
        let scan =
            |measure| cleanup.scan_tree(path, None, &policy, measure, &mut Vec::new(), Some(&meta));
        let bytes = scan(true)?;
        require_cargo_age(path, cutoff, cleanup.end)?;
        cleanup.remove(
            root,
            path,
            clone,
            &meta,
            bytes,
            (
                self.apply,
                "idle-build-output",
                Some(OutputRemoval::Cargo(original, cutoff)),
            ),
            || {
                scan(false)?;
                check_cache()?;
                let leases = checkout_leases(std::iter::once(clone))?;
                require_cargo_age(path, cutoff, cleanup.end)?;
                Ok(leases)
            },
            report,
        )?;
        Ok(())
    }

    /// Finish a previously authorized output rename under today's project and process protections.
    pub(super) fn recover_output(
        &self,
        (root, clone): (&Path, &Path),
        original: &Path,
        parked: &Path,
        recheck: impl FnOnce() -> io::Result<()>,
        report: &mut Report,
    ) -> io::Result<()> {
        let cleanup = self.cleanup;
        let policy = output_policy(self, clone, original)?;
        let meta = cleanup.directory_metadata(root, parked)?;
        let bytes = cleanup.scan_tree(parked, None, &policy, true, &mut Vec::new(), Some(&meta))?;
        require_drive_size(crate::disk_runtime::disk_space(clone))?;
        cleanup.remove(
            root,
            parked,
            clone,
            &meta,
            bytes,
            (
                self.apply,
                "hand-writer-output-recovery",
                Some(OutputRemoval::Checkout(original)),
            ),
            || {
                recheck()?;
                checkout_leases(std::iter::once(clone))
            },
            report,
        )?;
        Ok(())
    }
}

/// The newest content or metadata change of any file in the clone. Folders are left out, so a
/// removal by this pass does not make the clone look used.
pub(super) fn newest_change(cleanup: &Cleanup<'_>, clone: &Path) -> io::Result<SystemTime> {
    let mut pending = vec![clone.to_path_buf()];
    let mut newest = 0;
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).map_err(tree_unavailable)? {
            cleanup.check_time()?;
            let path = entry.map_err(tree_unavailable)?.path();
            if crate::hand_writer_output::is_state_path(clone, &path)
                || super::reject_protected(&path).is_err()
            {
                continue;
            }
            let meta = fs::symlink_metadata(&path).map_err(tree_unavailable)?;
            if meta.is_dir() {
                pending.push(path);
            } else {
                newest = newest.max(meta.mtime()).max(meta.ctime());
            }
        }
    }
    Ok(UNIX_EPOCH + Duration::from_secs(newest.max(0) as u64))
}

/// An unreadable candidate is a local skip and does not stop the approval report.
pub(in crate::automatic_reap) fn tree_unavailable(error: io::Error) -> io::Error {
    if matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::TimedOut
    ) {
        return error;
    }
    io::Error::new(error.kind(), format!("cleanup tree unavailable: {error}"))
}

/// Use the shorter Cargo idle cutoff only on a drive below its free-space limit.
pub(crate) fn cargo_cutoff(now: SystemTime, under_pressure: bool) -> SystemTime {
    now - if under_pressure {
        OUTPUT
    } else {
        FINISHED_OUTPUT
    }
}

/// Check the output tree's own write times, including directory entries.
pub(crate) fn require_cargo_age(
    path: &Path,
    cutoff: SystemTime,
    end: std::time::Instant,
) -> io::Result<()> {
    let (_, newest) = crate::disk_hygiene::scan_children_until(
        path,
        &mut |_| std::time::Instant::now() < end,
        |_| Ok(true),
    )
    .map_err(tree_unavailable)?;
    if newest >= cutoff {
        return Err(io::Error::other("changed too recently"));
    }
    Ok(())
}

/// Refuse a clone, or its build output, that changed within its age limit.
pub(super) fn require_age(
    cleanup: &Cleanup<'_>,
    clone: &Path,
    output: Option<bool>,
    newest: SystemTime,
    now: SystemTime,
) -> io::Result<()> {
    require_drive_size(crate::disk_runtime::disk_space(clone))?;
    let limit = match output {
        None => CLONE,
        Some(_) if disk_pressure::held_below_limit(cleanup.state, fs::metadata(clone)?.dev())? => {
            OUTPUT_HELD
        }
        Some(true) => FINISHED_OUTPUT,
        Some(false) => OUTPUT,
    };
    if now.duration_since(newest).unwrap_or_default() <= limit {
        return Err(io::Error::other("changed too recently"));
    }
    Ok(())
}

/// Refuse missing and impossible filesystem capacities.
pub(super) fn require_drive_size(
    sample: io::Result<crate::disk_runtime::DiskSpace>,
) -> io::Result<()> {
    sample
        .and_then(crate::disk_runtime::DiskSpace::validate)
        .map(drop)
        .map_err(|error| unavailable("drive size unavailable", error))
}

/// Drive capacity is required independently of a zero free-space measurement.
#[cfg(test)]
#[test]
fn hand_writer_drive_capacity_must_be_possible() {
    use crate::disk_runtime::DiskSpace;
    for sample in [
        DiskSpace { free: 0, total: 0 },
        DiskSpace { free: 2, total: 1 },
    ] {
        let error = require_drive_size(Ok(sample)).unwrap_err();
        assert!(
            error.to_string().contains("drive size unavailable"),
            "{error}"
        );
    }
    require_drive_size(Ok(DiskSpace { free: 0, total: 1 })).unwrap();
}
