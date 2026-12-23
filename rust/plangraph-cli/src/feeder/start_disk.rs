//! The free disk a computer has for a new writer, for the tick and any other starter.
use super::adapters::Env;
use super::deadline::source_deadline;
use super::{same_host, Policy, Run};
use pg_worker_core::{disk_runtime::DiskSpace, work_disks};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Apply the start demand to the work drives that `env` names, counting on each drive the
/// writers of `host` in `runs` that have not built yet. Returns the free bytes of the selected
/// drive where it is tighter than `reported`, `reported` without a drive list, and the refusal
/// that names each drive, its free size and the size asked for.
pub fn free_disk_for_start(
    env: &Env,
    host: &str,
    runs: &[Run],
    policy: &Policy,
    reported: u64,
) -> Result<u64, String> {
    let mounts = work_disks::placement_disk_with_policy(
        env.get(work_disks::WORKTREE_MOUNTS).map(OsStr::new),
        env.get("PLANGRAPH_DISK_MIN_FREE_PERCENT").map(OsStr::new),
        env.get(pg_worker_core::host_profile::WORKTREE_POLICY)
            .map(OsStr::new),
        |mount| writers_to_build(runs, host, policy, mount),
        |mount| {
            work_disks::mounted_space_before(
                mount,
                source_deadline(),
                env.get("PATH").map(OsStr::new),
            )
        },
    );
    disk_limit(reported, mounts)
}

/// The writers of `host` in `runs` whose build has still to take room on the drive at `mount`.
pub fn writers_to_build(runs: &[Run], host: &str, policy: &Policy, mount: &Path) -> usize {
    let here = |run: &&Run| same_host(&run.host, host, policy) && run.build_to_come(mount);
    runs.iter().filter(here).count()
}

/// The tighter of the reported free size and the selected work drive's, or the drive refusal.
pub(super) fn disk_limit(
    reported: u64,
    work_disk: std::io::Result<Option<(PathBuf, DiskSpace)>>,
) -> Result<u64, String> {
    let disk = work_disk.map_err(|error| error.to_string())?;
    Ok(disk.map_or(reported, |(_, space)| reported.min(space.free)))
}

#[cfg(test)]
mod tests;
