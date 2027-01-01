//! Whether one more writer may start now, and on which work drive and build drive. The feeder
//! asks before every start; the native writer and the native batch ask when they take their
//! drives. Each drive is asked for the start demand, which counts the writers on it whose
//! first check has not ended.
use crate::{
    cargo_build_target::{self, MountProbe, Placement},
    disk_runtime::DiskSpace,
    host_profile::{drive_policy::Choice, Selection},
    run::record::is_terminal_status,
    work_disks,
};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
mod work_backing;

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

/// Identify writer records, including legacy records without an explicit role.
pub fn is_writer_record(role: &str, run_kind: &str) -> bool {
    run_kind != "affected-tests" && matches!(role, "" | "implement" | "writer" | "fix")
}

/// What a run record says of its build: `None` when it adds nothing to a drive's demand (no
/// writer, a queued or terminal run, or a writer that [`is_built`]), else the drives it names.
pub fn build_to_come(
    role: &str,
    run_kind: &str,
    status: &str,
    first_check_ended: &Value,
    fast_checks: &Value,
    cwd: &Value,
    cargo_build: &Value,
) -> Option<Unbuilt> {
    let writer =
        status != "queued" && !is_terminal_status(status) && is_writer_record(role, run_kind);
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

/// The drives one more writer uses: no work drive where the host lists none, and no build drive
/// only in the answer to a question about a host that is not registered as a writer host and
/// lists none.
#[derive(Debug)]
pub struct Drives {
    pub work: Option<(PathBuf, DiskSpace)>,
    pub build: Option<Placement>,
}

impl Drives {
    /// The refusal of a byte `floor` on a drive of this start: the reading the drive was chosen
    /// by, less the room of the `unbuilt` writers on it. `lookup` is the one the drives were
    /// chosen with.
    pub fn below_floor(
        &self,
        lookup: &dyn Fn(&str) -> Option<OsString>,
        unbuilt: &[Unbuilt],
        floor: u64,
    ) -> Option<String> {
        let mounts = work_drives(lookup(work_disks::DRIVE_VARIABLES[0]));
        let short = |mount: &Path, role, free| {
            let writers = writers_on(unbuilt, &mounts, mount, role);
            let reserved = work_disks::UNBUILT_WRITER_BYTES.saturating_mul(writers as u64);
            let asked = floor.saturating_add(reserved);
            (free < asked).then(|| {
                format!(
                    "disk_low: {} is below the disk floor: {}",
                    mount.display(),
                    work_disks::gigabytes(free, asked)
                )
            })
        };
        let work = self.work.as_ref().and_then(|(root, space)| {
            let mount = mounts
                .iter()
                .find(|mount| work_disks::worktree_root(mount) == *root);
            short(mount.map_or(root, PathBuf::as_path), Role::Work, space.free)
        });
        work.or_else(|| {
            let build = self.build.as_ref()?;
            short(build.mount.as_deref()?, Role::Build, build.free_bytes?)
        })
    }
}

/// May one more writer of `host` start now beside the `unbuilt` ones? The drive of each list
/// that its own rule takes among those that meet the start demand, or the refusal that names
/// each drive with what it has and what was asked. A held build pressure refuses. `pin` is the
/// build drive admission chose: one whose mount is gone or unreadable refuses, and it is kept
/// while it has room. `lookup` gives every variable the choice reads. `intent` only says
/// whether a round-robin turn is used.
pub fn next_start(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Unbuilt],
    pin: Option<&Placement>,
    host: &str,
    intent: Intent,
    work_sample: impl Fn(&Path) -> io::Result<DiskSpace>,
    build_probe: &impl MountProbe,
) -> io::Result<Drives> {
    next_start_with_work(
        lookup,
        unbuilt,
        pin,
        host,
        intent,
        |path| work_sample(path).map(Into::into),
        build_probe,
    )
}

/// Use the same start policy for a single filesystem or a guest with required backing.
fn next_start_with_work(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Unbuilt],
    pin: Option<&Placement>,
    host: &str,
    intent: Intent,
    work_sample: impl Fn(&Path) -> io::Result<work_disks::DriveSpace>,
    build_probe: &impl MountProbe,
) -> io::Result<Drives> {
    let once = OneReading {
        inner: build_probe,
        read: RefCell::default(),
    };
    // A held temp folder or an unreadable record refuses before any drive takes a turn.
    crate::disk_pressure::admit_beforehand(
        lookup,
        crate::disk_pressure::Checkout::Absent("start: its checkout is chosen below"),
    )?;
    if let Some(pin) = pin {
        pin.check_supplied(&once)?;
    }
    let work = select_work_drive(lookup, unbuilt, intent, work_sample)?;
    let probe = StartProbe {
        inner: &once,
        unbuilt,
        work: work_drives(lookup(work_disks::DRIVE_VARIABLES[0])),
    };
    let preview = intent == Intent::Ask;
    let build = cargo_build_target::start_build(lookup, pin, host, preview, &probe)?;
    // A hold refuses only a start whose work or build drive is the held one.
    let mut places = Vec::new();
    match &work {
        Some((path, _)) => places.push(crate::disk_pressure::path_device(path)),
        // Without a work drive the checkout goes under the spawn state directory.
        None => {
            if let Ok(state) = crate::cleanup_policy::site_state_from(lookup) {
                places.push(crate::disk_pressure::path_device(&state));
            }
        }
    }
    if let Some(placement) = &build {
        places.push(placement.device);
    }
    crate::disk_pressure::admit_devices_with(lookup, &places)?;
    Ok(Drives { work, build })
}

/// Take the drives of a writer that starts on this computer now, from its own drive variables
/// and mounts.
pub fn take_drives(unbuilt: &[Unbuilt], pin: Option<&Placement>, host: &str) -> io::Result<Drives> {
    let lookup = |key: &str| std::env::var_os(key);
    next_start(
        &lookup,
        unbuilt,
        pin,
        host,
        Intent::Take,
        work_disks::mounted_space,
        &system_probe(),
    )
    .map_err(disk_refusal)
}

/// Preview staged work backing without taking a cursor turn or admitting a writer.
///
/// The caller must verify the live attachment from trusted host evidence. It receives
/// the exact guest mount, the canonical VHDX path and the deadline for that check.
#[cfg(target_os = "linux")]
pub fn preview_work_backing(
    unbuilt: &[Unbuilt],
    verify_attachment: impl Fn(&Path, &Path, std::time::Instant) -> io::Result<()>
        + Clone
        + Send
        + 'static,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    let lookup = |key: &str| std::env::var_os(key);
    select_work_drive(
        &lookup,
        unbuilt,
        Intent::Ask,
        work_backing::local_sampler(verify_attachment),
    )
}

/// Preserve disk refusal classification without replacing an existing structured refusal.
fn disk_refusal(error: io::Error) -> io::Error {
    let detail = error.to_string();
    if detail.starts_with("disk_low:") {
        error
    } else {
        io::Error::new(error.kind(), format!("disk_low: {detail}"))
    }
}

/// The work drive half of [`next_start`]: its worktree root and free space.
pub fn next_work_drive(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Unbuilt],
    intent: Intent,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    select_work_drive(lookup, unbuilt, intent, |mount| {
        sample(mount).map(Into::into)
    })
}

/// Check start demand for every filesystem before ranking the work drive by usable free bytes.
fn select_work_drive(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Unbuilt],
    intent: Intent,
    sample: impl Fn(&Path) -> io::Result<work_disks::DriveSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    select_work_drive_on(
        lookup,
        unbuilt,
        intent,
        sample,
        &crate::disk_pressure::path_device,
    )
}

/// [`select_work_drive`] with the device of a mount read by `device`.
fn select_work_drive_on(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    unbuilt: &[Unbuilt],
    intent: Intent,
    sample: impl Fn(&Path) -> io::Result<work_disks::DriveSpace>,
    device: &dyn Fn(&Path) -> Option<u64>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    let [mounts, policy, selection, percent] = work_disks::DRIVE_VARIABLES.map(lookup);
    let rule = Selection::of_order(selection.and_then(|value| value.into_string().ok()));
    let work = work_drives(mounts.clone());
    let choice = Choice {
        new_writer: true,
        preview: intent == Intent::Ask,
        unheld: false,
        state: crate::cleanup_policy::site_state_from(lookup).ok(),
    };
    let held = crate::disk_pressure::held_in(choice.state.as_deref());
    work_disks::resolve_worktree(
        mounts.as_deref(),
        percent.as_deref(),
        policy.as_deref(),
        rule,
        &choice,
        |mount| {
            // A mount that cannot be read stays a fault: the sample comes before the hold.
            let space = sample(mount)?;
            // A held drive takes no new work folder while another one has room.
            if let Some(device) = device(mount).filter(|device| held.contains(device)) {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    format!("disk_low: build hold on device {device}"),
                ));
            }
            let writers = if space.windows_guest {
                unbuilt.len()
            } else {
                writers_on(unbuilt, &work, mount, Role::Work)
            };
            work_disks::placement_space(space.guest, writers)?;
            if let Some(backing) = space.backing {
                // Run records do not yet retain backing identities. Each unfinished writer
                // could use this Windows volume, including through a different guest mount.
                work_disks::placement_space(backing, unbuilt.len()).map_err(|error| {
                    io::Error::new(error.kind(), format!("backing volume: {error}"))
                })?;
            }
            Ok(space)
        },
    )
    .map_err(disk_refusal)
}

/// The work drives a host lists.
fn work_drives(mounts: Option<OsString>) -> Vec<PathBuf> {
    work_disks::configured_list(mounts.as_deref()).unwrap_or_default()
}

/// The first answer of a drive: its space, or the kind and text of the error.
type Reading = Result<DiskSpace, (io::ErrorKind, String)>;

/// A build mount probe that reads each drive once: a later question gets the first answer.
struct OneReading<'a, P> {
    inner: &'a P,
    read: RefCell<HashMap<PathBuf, Reading>>,
}

impl<P: MountProbe> MountProbe for OneReading<'_, P> {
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
        let read = || {
            let sample = self.inner.sample(path);
            sample.map_err(|error| (error.kind(), error.to_string()))
        };
        let mut known = self.read.borrow_mut();
        let first = known.entry(path.to_path_buf()).or_insert_with(read);
        first
            .clone()
            .map_err(|(kind, reason)| io::Error::new(kind, reason))
    }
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
