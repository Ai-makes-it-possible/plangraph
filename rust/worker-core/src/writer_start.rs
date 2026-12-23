//! Whether one more writer may start now, and on which work drive and build drive. The feeder
//! asks before every start; the native writer and the native batch ask when they take their
//! drives. Each drive is asked for the start demand, which counts the writers on it whose
//! first check has not ended.
use crate::{
    cargo_build_target::{self, MountProbe, Placement},
    disk_runtime::DiskSpace,
    host_profile::Selection,
    run::record::releases_ownership,
    work_disks,
};
use serde_json::Value;
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

/// What a run record says of its build: `None` when it adds nothing to a drive's demand (no
/// writer, an ended run, or a first check that has ended), else the build drive it names. A
/// check that runs again does not undo the mark of the first one that ended.
pub fn build_to_come(
    role: &str,
    status: &str,
    fast_checks: &Value,
    first_check_ended: &Value,
    cargo_build: &Value,
) -> Option<Option<PathBuf>> {
    let writer = !releases_ownership(status) && !matches!(role, "review" | "research");
    let ended = first_check_ended == true
        || matches!(fast_checks["status"].as_str(), Some("passed" | "failed"));
    (writer && !ended).then(|| cargo_build["mount"].as_str().map(PathBuf::from))
}

/// Keep in a run record that a check of its writer has ended, passed or failed. A retry sets
/// the status back to running and does not make the writer unbuilt again.
pub fn keep_first_check(record: &mut Value) {
    let status = record["fast_checks"]["status"].as_str();
    if matches!(status, Some("passed" | "failed")) {
        record["first_check_ended"] = Value::Bool(true);
    }
}

/// The writers of `unbuilt` whose build takes room on `mount`; one that names no drive counts
/// on every drive.
pub fn writers_on(unbuilt: &[Option<PathBuf>], mount: &Path) -> usize {
    let here = |drive: &&Option<PathBuf>| drive.as_deref().is_none_or(|own| own == mount);
    unbuilt.iter().filter(here).count()
}

/// The probe of this computer's own build mounts.
pub fn system_probe() -> impl MountProbe {
    cargo_build_target::BuildMountProbe
}

/// A question leaves the round-robin turns alone; taking the drives uses one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Intent {
    Ask,
    Take,
}

/// The drives one more writer uses; `None` where the host lists none of that kind.
#[derive(Debug)]
pub struct Drives {
    pub work: Option<(PathBuf, DiskSpace)>,
    pub build: Option<Placement>,
}

/// May one more writer of `host` start now beside the `unbuilt` ones? The drive of each list
/// that its own rule takes among those that meet the start demand, or the refusal that names
/// each drive with what it has and what was asked. `pin` is the build drive admission chose;
/// it is kept while it has room. `lookup` gives the drive variables of the host.
pub fn next_start(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Option<PathBuf>],
    pin: Option<&Placement>,
    host: &str,
    intent: Intent,
    work_sample: impl Fn(&Path) -> io::Result<DiskSpace>,
    build_probe: &impl MountProbe,
) -> io::Result<Drives> {
    let work = next_work_drive(lookup, unbuilt, intent, work_sample)?;
    let probe = StartProbe {
        inner: build_probe,
        unbuilt,
    };
    let take = intent == Intent::Take;
    let build = cargo_build_target::start_build(lookup, pin, host, take, &probe)?;
    Ok(Drives { work, build })
}

/// Take the drives of a writer that starts on this computer now, from its own drive variables
/// and mounts, under the disk pressure admission of every build.
pub fn take_drives(
    unbuilt: &[Option<PathBuf>],
    pin: Option<&Placement>,
    host: &str,
) -> io::Result<Drives> {
    crate::disk_pressure::admit()?;
    let lookup = |key: &str| std::env::var_os(key);
    let sample = work_disks::mounted_space;
    let probe = system_probe();
    next_start(&lookup, unbuilt, pin, host, Intent::Take, sample, &probe)
}

/// The work drive half of [`next_start`]: its worktree root and free space.
pub fn next_work_drive(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Option<PathBuf>],
    intent: Intent,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    let [mounts, policy, selection, percent] = work_disks::DRIVE_VARIABLES.map(lookup);
    let rule = Selection::of_order(selection.and_then(|value| value.into_string().ok()));
    work_disks::resolve_worktree(
        mounts.as_deref(),
        percent.as_deref(),
        policy.as_deref(),
        rule,
        intent == Intent::Ask,
        |mount| work_disks::placement_space(sample(mount)?, writers_on(unbuilt, mount)),
    )
}

/// A build mount probe whose samples refuse a drive without room for one more start.
struct StartProbe<'a, P> {
    inner: &'a P,
    unbuilt: &'a [Option<PathBuf>],
}

impl<P: MountProbe> MountProbe for StartProbe<'_, P> {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        self.inner.mount_points()
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        self.inner.identity(path)
    }
    fn writable(&self, path: &Path, directory: bool) -> bool {
        self.inner.writable(path, directory)
    }
    fn sample(&self, path: &Path) -> io::Result<DiskSpace> {
        let writers = writers_on(self.unbuilt, path);
        work_disks::placement_space(self.inner.sample(path)?, writers)
    }
}

#[cfg(test)]
mod tests;
