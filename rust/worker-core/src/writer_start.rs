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

/// A writer whose build is still to come: the checkout it works in and the mount of its build,
/// each `None` where the record names none.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Unbuilt {
    pub cwd: Option<PathBuf>,
    pub build: Option<PathBuf>,
}

/// Which of a writer's two drives is asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Work,
    Build,
}

/// Whether a run record says that its writer has built: the mark of a check program that was
/// launched and ended, or stored checks that passed, which is all an older record holds. A check
/// that runs again or one that never started changes nothing.
pub fn is_built(first_check_ended: &Value, fast_checks: &Value) -> bool {
    first_check_ended == true || fast_checks["status"] == "passed"
}

/// Keeps on a run record that its writer has built, before its stored checks are replaced or
/// dropped: an older record says so only by checks that passed.
pub fn keep_built(record: &mut Value) {
    if is_built(&record["first_check_ended"], &record["fast_checks"]) {
        record["first_check_ended"] = true.into();
    }
}

/// What a run record says of its build: `None` when it adds nothing to a drive's demand (no
/// writer, an ended run, or a writer that [`is_built`]), else the drives it names.
pub fn build_to_come(
    role: &str,
    status: &str,
    first_check_ended: &Value,
    fast_checks: &Value,
    cwd: &Value,
    cargo_build: &Value,
) -> Option<Unbuilt> {
    let writer = !releases_ownership(status) && !matches!(role, "review" | "research");
    let path = |value: &Value| value.as_str().map(PathBuf::from);
    (writer && !is_built(first_check_ended, fast_checks)).then(|| Unbuilt {
        cwd: path(cwd),
        build: path(&cargo_build["mount"]),
    })
}

/// The writers of `unbuilt` that take room on `mount`, asked for as a drive of `role`. A writer
/// is on the drive of its checkout, found among the `work` drives, and on the drive of its
/// build; one whose drive of that role is unknown counts on every drive of it. Each counts once.
pub fn writers_on(unbuilt: &[Unbuilt], work: &[PathBuf], mount: &Path, role: Role) -> usize {
    let takes_room = |writer: &&Unbuilt| {
        let checkout = writer.cwd.as_deref().and_then(|cwd| {
            work.iter()
                .find(|drive| cwd.starts_with(work_disks::worktree_root(drive)))
                .map(PathBuf::as_path)
        });
        let build = writer.build.as_deref();
        let own = match role {
            Role::Work => checkout,
            Role::Build => build,
        };
        own.is_none() || checkout == Some(mount) || build == Some(mount)
    };
    unbuilt.iter().filter(takes_room).count()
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
/// each drive with what it has and what was asked. `pin` is the build drive admission chose:
/// one whose mount is gone or unreadable refuses, and it is kept while it has room. `lookup`
/// gives the drive variables of the host.
pub fn next_start(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Unbuilt],
    pin: Option<&Placement>,
    host: &str,
    intent: Intent,
    work_sample: impl Fn(&Path) -> io::Result<DiskSpace>,
    build_probe: &impl MountProbe,
) -> io::Result<Drives> {
    if let Some(pin) = pin {
        pin.check_supplied(build_probe)?;
    }
    let work = next_work_drive(lookup, unbuilt, intent, work_sample)?;
    let probe = StartProbe {
        inner: build_probe,
        unbuilt,
        work: work_drives(lookup(work_disks::DRIVE_VARIABLES[0])),
    };
    let take = intent == Intent::Take;
    let build = cargo_build_target::start_build(lookup, pin, host, take, &probe)?;
    Ok(Drives { work, build })
}

/// Take the drives of a writer that starts on this computer now, from its own drive variables
/// and mounts, under the disk pressure admission of every build.
pub fn take_drives(unbuilt: &[Unbuilt], pin: Option<&Placement>, host: &str) -> io::Result<Drives> {
    crate::disk_pressure::admit()?;
    let lookup = |key: &str| std::env::var_os(key);
    let sample = work_disks::mounted_space;
    let probe = system_probe();
    next_start(&lookup, unbuilt, pin, host, Intent::Take, sample, &probe)
}

/// The work drive half of [`next_start`]: its worktree root and free space.
pub fn next_work_drive(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Unbuilt],
    intent: Intent,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    let [mounts, policy, selection, percent] = work_disks::DRIVE_VARIABLES.map(lookup);
    let rule = Selection::of_order(selection.and_then(|value| value.into_string().ok()));
    let work = work_drives(mounts.clone());
    work_disks::resolve_worktree(
        mounts.as_deref(),
        percent.as_deref(),
        policy.as_deref(),
        rule,
        intent == Intent::Ask,
        |mount| {
            let writers = writers_on(unbuilt, &work, mount, Role::Work);
            work_disks::placement_space(sample(mount)?, writers)
        },
    )
}

/// The work drives a host lists.
fn work_drives(mounts: Option<OsString>) -> Vec<PathBuf> {
    work_disks::configured_list(mounts.as_deref()).unwrap_or_default()
}

/// A build mount probe whose samples refuse a drive without room for one more start.
struct StartProbe<'a, P> {
    inner: &'a P,
    unbuilt: &'a [Unbuilt],
    work: Vec<PathBuf>,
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
        let writers = writers_on(self.unbuilt, &self.work, path, Role::Build);
        work_disks::placement_space(self.inner.sample(path)?, writers)
    }
}

#[cfg(test)]
mod tests;
