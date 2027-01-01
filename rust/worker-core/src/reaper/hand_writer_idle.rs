//! How long a clone has been unchanged, and which of its folders are rebuildable output.
use super::super::{checkout_target_paths, Cleanup};
use super::{proof::StatusUnreadable, unavailable};
use crate::{disk_pressure, sweep_facts};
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
pub(super) const FINISHED_OUTPUT: Duration = Duration::from_secs(6 * 3600);
/// The clone itself stays this long.
const CLONE: Duration = Duration::from_secs(48 * 3600);

/// The relative path of an ignored `node_modules` folder named by one status row.
pub(super) fn ignored_modules(row: &[u8]) -> Option<&str> {
    let path = row.strip_prefix(b"!! ")?.strip_suffix(b"/")?;
    let path = std::str::from_utf8(path).ok()?;
    (path == "node_modules" || path.ends_with("/node_modules")).then_some(path)
}

/// The Cargo targets and ignored `node_modules` folders of one clone.
pub(super) fn build_outputs(
    cleanup: &Cleanup<'_>,
    clone: &Path,
) -> io::Result<Vec<(String, PathBuf)>> {
    let status = sweep_facts::checkout_status(clone, cleanup.end)
        .map_err(|error| io::Error::other(StatusUnreadable(error)))?;
    // Cargo targets first, then what Git itself reports as ignored.
    let mut outputs: Vec<_> = checkout_target_paths(clone)
        .map(|(relative, path)| (relative.to_owned(), path))
        .collect();
    outputs.extend(
        status
            .split(|&byte| byte == 0)
            .filter_map(ignored_modules)
            .map(|relative| (relative.to_owned(), clone.join(relative))),
    );
    Ok(outputs)
}

/// The newest content or metadata change of any file in the clone. Folders are left out, so a
/// removal by this pass does not make the clone look used.
pub(super) fn newest_change(cleanup: &Cleanup<'_>, clone: &Path) -> io::Result<SystemTime> {
    let unreadable = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => error,
        _ => unavailable("cleanup tree unavailable", error),
    };
    let mut pending = vec![clone.to_path_buf()];
    let mut newest = 0;
    let reclaim_state = crate::hand_writer_output::state_path(clone);
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(folder).map_err(unreadable)? {
            cleanup.check_time()?;
            let path = entry.map_err(unreadable)?.path();
            if path == reclaim_state || super::reject_protected(&path).is_err() {
                continue;
            }
            let meta = fs::symlink_metadata(&path).map_err(unreadable)?;
            if meta.is_dir() {
                pending.push(path);
            } else {
                newest = newest.max(meta.mtime()).max(meta.ctime());
            }
        }
    }
    Ok(UNIX_EPOCH + Duration::from_secs(newest.max(0) as u64))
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
