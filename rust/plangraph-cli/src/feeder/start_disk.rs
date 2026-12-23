//! The drives a computer has for a new writer, for the tick and any other starter.
use super::adapters::Env;
use super::deadline::source_deadline;
use super::{same_host, Policy, Run};
use pg_worker_core::{
    cargo_build_target::MountProbe,
    disk_runtime::DiskSpace,
    work_disks,
    writer_start::{self, Drives, Intent},
};
use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

/// Ask the shared chooser whether `host`, named by the drive variables of `env`, may start one
/// more writer beside `runs`. Returns the drives it would take, or the refusal that names each
/// drive, its free size and the size asked for.
pub fn next_drives(
    env: &Env,
    host: &str,
    runs: &[Run],
    policy: &Policy,
    work_sample: impl Fn(&Path) -> io::Result<DiskSpace>,
    build_probe: &impl MountProbe,
) -> Result<Drives, String> {
    let lookup = |key: &str| env.get(key).map(OsString::from);
    let unbuilt = builds_to_come(runs, host, policy);
    writer_start::next_start(
        &lookup,
        &unbuilt,
        None,
        host,
        Intent::Ask,
        work_sample,
        build_probe,
    )
    .map_err(|error| error.to_string())
}

/// [`next_drives`] on the mounted drives of this computer.
pub(super) fn drives_here(
    env: &Env,
    host: &str,
    runs: &[Run],
    policy: &Policy,
) -> Result<Drives, String> {
    let path = env.get("PATH").map(OsStr::new);
    let sample = |mount: &Path| work_disks::mounted_space_before(mount, source_deadline(), path);
    let probe = writer_start::system_probe();
    next_drives(env, host, runs, policy, sample, &probe)
}

/// The build drive of each writer of `host` in `runs` whose first check has not ended.
pub fn builds_to_come(runs: &[Run], host: &str, policy: &Policy) -> Vec<Option<PathBuf>> {
    let here = |run: &&Run| same_host(&run.host, host, policy);
    runs.iter()
        .filter(here)
        .filter_map(Run::build_to_come)
        .collect()
}

/// The tighter of the reported free size and the selected work drive's, or the drive refusal.
pub(super) fn disk_limit(reported: u64, drives: Result<Drives, String>) -> Result<u64, String> {
    let work = drives?.work;
    Ok(work.map_or(reported, |(_, space)| reported.min(space.free)))
}

#[cfg(test)]
mod tests;
