//! Fast free-space sampling and hysteresis for local build admission.
use crate::{lockfile, run::record_io};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, env, fs, io, path::Path};

#[cfg(target_os = "linux")]
#[path = "disk_pressure_builds.rs"]
mod builds;
#[cfg(target_os = "linux")]
pub use builds::control_builds;
#[cfg(target_os = "linux")]
pub(crate) use builds::explicit_cargo_target;
#[cfg(target_os = "linux")]
#[path = "disk_pressure_stalls.rs"]
mod stalls;

type StoppedSample = (String, Vec<String>);

pub(crate) const FILE: &str = "disk-build-pressure.json";
const LOCK: &str = "disk-build-pressure.lock";
const HORIZON_S: u128 = 600;
const MAX_SAMPLE_GAP_S: u64 = 60;
/// Host-link rule for changes in build pressure.
pub const RULE: &str = "disk-build-pressure";
/// Host-link rule for a sustained stop of a build.
pub const STOPPED_BUILD_RULE: &str = "disk-builds-stopped";

/// Check an actual mounted filesystem independently of any Cargo or worktree directory.
#[cfg(target_os = "linux")]
pub fn validate_work_mount(path: &Path) -> io::Result<()> {
    if path.parent().is_none() || path.canonicalize()? != path || !path.is_dir() {
        return Err(io::Error::other("invalid work mount"));
    }
    if crate::reap_journal::mount_points()?
        .iter()
        .any(|mount| mount == path)
    {
        return Ok(());
    }
    Err(io::Error::other("work mount unavailable"))
}

#[derive(Clone, Copy)]
pub struct Limits {
    floor: u64,
    hold: u64,
    resume: u64,
}

impl Limits {
    /// Set the hard floor, immediate hold line and higher recovery line in bytes.
    pub fn new(floor: u64, hold: u64, resume: u64) -> io::Result<Self> {
        if floor == 0 || floor >= hold || hold >= resume {
            return Err(io::Error::other(
                "disk pressure requires 0 < floor < hold < resume",
            ));
        }
        Ok(Self {
            floor,
            hold,
            resume,
        })
    }

    /// Read the host's configured thresholds.
    pub fn configured() -> io::Result<Self> {
        let gib = |key, default: u64| {
            let value = match env::var(key) {
                Ok(value) => value.parse::<u64>().map_err(io::Error::other)?,
                Err(env::VarError::NotPresent) => default,
                Err(error) => return Err(io::Error::other(error)),
            };
            value
                .checked_mul(1 << 30)
                .ok_or_else(|| io::Error::other(format!("{key} is too large")))
        };
        Self::new(
            gib("PG_DISK_FLOOR_GIB", 5)?,
            gib("PG_DISK_HOLD_GIB", 10)?,
            gib("PG_DISK_RESUME_GIB", 15)?,
        )
    }

    /// Whether this free-space reading is at the immediate build hold line.
    pub(crate) fn holds(self, free: u64) -> bool {
        free <= self.hold
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Device {
    at: u64,
    free: u64,
    held_since: Option<u64>,
    alarm: bool,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Snapshot {
    devices: BTreeMap<u64, Device>,
    #[serde(default)]
    events: Vec<Event>,
    #[cfg(target_os = "linux")]
    #[serde(default)]
    stopped_builds: stalls::Stops,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Hold,
    Resume,
    Alarm,
}

#[derive(Deserialize, Serialize)]
struct Event {
    device: u64,
    status: Status,
    free_bytes: u64,
    observed_at: u64,
}

impl Snapshot {
    /// Whether admission is still held on at least one observed work filesystem.
    pub fn cleanup_needed(&self) -> bool {
        self.devices
            .values()
            .any(|sample| sample.held_since.is_some())
    }

    /// Queue independently acknowledged alerts for routing and the attended inbox.
    #[cfg(target_os = "linux")]
    pub fn publish(&self, state: &Path) -> io::Result<()> {
        if self.events.is_empty() && !self.stopped_builds.pending() {
            return Ok(());
        }
        let host = crate::host_link::disk_hygiene_alert_host()?;
        for event in &self.events {
            let mut row = serde_json::to_value(event)?;
            row["rule"] = RULE.into();
            row["item_key"] =
                "plangraph:LE-DISK-FILL-RATE-NOT-WATCHED-BUILDS-NOT-HELD-BEFORE-THE-FLOOR".into();
            // Hold and alarm can be emitted from the same sample.
            let time = std::time::Duration::new(
                event.observed_at,
                u32::from(event.status == Status::Alarm),
            );
            for recipient in ["routing", "attended-impl"] {
                crate::host_link::enqueue_disk_hygiene_to(
                    state,
                    time,
                    &host,
                    recipient,
                    row.clone(),
                )?;
            }
        }
        for recipient in ["routing", "attended-impl"] {
            self.stopped_builds.publish(state, &host, recipient)?;
        }
        Ok(())
    }
}

/// Read missing state as an unsampled host and retain any established hold across restarts.
fn read(state: &Path) -> io::Result<Snapshot> {
    match fs::read(state.join(FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Snapshot::default()),
        Err(error) => Err(error),
    }
}

/// Use the short output age only for a sampled hold below the device's hold line.
#[cfg(target_os = "linux")]
pub(crate) fn held_below_limit(state: &Path, device: u64) -> io::Result<bool> {
    let Some(row) = read(state)?.devices.get(&device).copied() else {
        return Ok(false);
    };
    Ok(row.held_since.is_some() && Limits::configured()?.holds(row.free))
}

/// Raise the cleanup floor to the resume line on any currently held device.
pub(crate) fn held_cleanup_floors(state: &Path) -> io::Result<BTreeMap<u64, u64>> {
    let snapshot = read(state)?;
    if !snapshot.cleanup_needed() {
        return Ok(BTreeMap::new());
    }
    let resume = Limits::configured()?.resume;
    Ok(snapshot
        .devices
        .into_iter()
        .filter_map(|(device, sample)| sample.held_since.map(|_| (device, resume)))
        .collect())
}

/// Apply one set of device measurements and preserve holds for unavailable devices.
pub fn record(
    state: &Path,
    at: u64,
    free: BTreeMap<u64, u64>,
    limits: Limits,
) -> io::Result<Snapshot> {
    record_observed(state, at, free, limits, false, None, |_| Ok(()))
}

/// Record the timer's free-space and stopped-process samples with the same outbox recovery.
#[cfg(target_os = "linux")]
pub fn record_tick(
    state: &Path,
    at: u64,
    free: BTreeMap<u64, u64>,
    limits: Limits,
    complete: bool,
) -> io::Result<Snapshot> {
    let stopped = Some(stalls::sample());
    record_observed(state, at, free, limits, complete, stopped, |snapshot| {
        snapshot.publish(state)
    })
}

/// Persist the sampled device and process transitions before publishing any alarm.
fn record_observed(
    state: &Path,
    at: u64,
    free: BTreeMap<u64, u64>,
    limits: Limits,
    complete: bool,
    stopped: Option<io::Result<StoppedSample>>,
    publish: impl FnOnce(&Snapshot) -> io::Result<()>,
) -> io::Result<Snapshot> {
    record_io::ensure_private_dir(state)?;
    let _lease = lockfile::try_lock(&state.join(LOCK))
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("disk pressure sampler already running"))?;
    let mut snapshot = read(state)?;
    #[cfg(not(target_os = "linux"))]
    let _ = stopped;
    #[cfg(target_os = "linux")]
    let stopped_sampled = stopped.is_some();
    #[cfg(target_os = "linux")]
    let resumed = match stopped {
        Some(Ok((boot, ids))) => snapshot.stopped_builds.observe(at, boot, ids),
        Some(Err(error)) => {
            eprintln!("disk pressure: stopped builds unavailable: {error}");
            false
        }
        None => false,
    };
    // A complete sample can retire devices renumbered on remount or replaced in configuration.
    if complete {
        snapshot
            .devices
            .retain(|device, _| free.contains_key(device));
    }
    for (device, free_bytes) in free {
        let previous = snapshot.devices.get(&device).copied();
        let held = previous.and_then(|sample| sample.held_since);
        let projected = previous.is_some_and(|sample| {
            let gap = at.saturating_sub(sample.at);
            let lost = sample.free.saturating_sub(free_bytes);
            gap > 0
                && gap <= MAX_SAMPLE_GAP_S
                && lost > 0
                && u128::from(lost) * HORIZON_S
                    >= u128::from(free_bytes.saturating_sub(limits.floor)) * u128::from(gap)
        });
        let hold =
            limits.holds(free_bytes) || projected || (held.is_some() && free_bytes < limits.resume);
        let alarm = free_bytes <= limits.floor;
        if hold != held.is_some() {
            snapshot.events.push(Event {
                device,
                status: if hold { Status::Hold } else { Status::Resume },
                free_bytes,
                observed_at: at,
            });
        }
        if alarm && previous.is_none_or(|sample| !sample.alarm) {
            snapshot.events.push(Event {
                device,
                status: Status::Alarm,
                free_bytes,
                observed_at: at,
            });
        }
        snapshot.devices.insert(
            device,
            Device {
                at,
                free: free_bytes,
                held_since: hold.then(|| held.unwrap_or(at)),
                alarm,
            },
        );
    }
    // A delivery failure must still close admission and allow the cleanup request.
    let path = state.join(FILE);
    record_io::atomic_write_private(&path, &serde_json::to_vec(&snapshot)?)?;
    #[cfg(target_os = "linux")]
    if resumed {
        println!("disk pressure: build stop cleared");
    }
    #[cfg(target_os = "linux")]
    let pending_stops = stopped_sampled && snapshot.stopped_builds.pending();
    #[cfg(not(target_os = "linux"))]
    let pending_stops = false;
    if !snapshot.events.is_empty() || pending_stops {
        match publish(&snapshot) {
            Ok(()) => {
                snapshot.events.clear();
                #[cfg(target_os = "linux")]
                if stopped_sampled {
                    snapshot.stopped_builds.acknowledge();
                }
                record_io::atomic_write_private(&path, &serde_json::to_vec(&snapshot)?)?;
            }
            Err(error) => eprintln!("ALERT disk pressure enqueue failed: {error}"),
        }
    }
    Ok(snapshot)
}

/// Reject new builds while a measured filesystem is held.
pub fn require_capacity(state: &Path) -> io::Result<()> {
    require_capacity_on(state, &[None])
}

/// Reject a build whose own filesystems are held: `places` are the devices of its build
/// folder, temp folder and checkout. A place that is not known (`None`) leaves the check as
/// wide as [`require_capacity`]: any held device refuses.
pub fn require_capacity_on(state: &Path, places: &[Option<u64>]) -> io::Result<()> {
    let snapshot = read(state).map_err(|error| {
        io::Error::other(format!("disk_low: cannot read build pressure: {error}"))
    })?;
    let unknown = places.is_empty() || places.iter().any(Option::is_none);
    if let Some((device, sample)) = snapshot.devices.into_iter().find(|(device, sample)| {
        sample.held_since.is_some() && (unknown || places.contains(&Some(*device)))
    }) {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "disk_low: build hold on device {device}, {} bytes free",
                sample.free
            ),
        ));
    }
    Ok(())
}

/// Apply pressure admission, on the state directory of the environment that `lookup` reads, to
/// a build that uses only the devices in `places`.
pub(crate) fn admit_on_with(
    lookup: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    places: &[Option<u64>],
) -> io::Result<()> {
    crate::cleanup_policy::site_state_from(lookup)
        .map_or(Ok(()), |state| require_capacity_on(&state, places))
}

/// Admit a build placed on `placement`, with its temp folder from the environment that
/// `lookup` reads and, when the caller knows it, the `checkout` the build runs in. A
/// placement without a recorded device is read from its folder.
pub(crate) fn admit_placement_with(
    lookup: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    placement: &crate::cargo_build_target::Placement,
    checkout: Option<&Path>,
) -> io::Result<()> {
    let target = placement
        .device
        .or_else(|| path_device(&placement.primary));
    let mut own = vec![target];
    own.extend(checkout.map(path_device));
    admit_devices_with(lookup, &own)
}

/// Admit a start that uses the devices in `own` and the temp folder of the environment that
/// `lookup` reads. A start places its checkout in `own`.
pub(crate) fn admit_devices_with(
    lookup: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    own: &[Option<u64>],
) -> io::Result<()> {
    let temp = lookup("TMPDIR")
        .filter(|value| !value.is_empty())
        .map_or_else(env::temp_dir, Into::into);
    let mut places = own.to_vec();
    places.push(path_device(&temp));
    admit_on_with(lookup, &places)
}

/// [`admit_placement_with`] in the process environment.
pub(crate) fn admit_placement(
    placement: &crate::cargo_build_target::Placement,
    checkout: Option<&Path>,
) -> io::Result<()> {
    admit_placement_with(&|key| env::var_os(key), placement, checkout)
}

/// The filesystems the sampler holds in the record under `state`; empty when none is held, there
/// is no state directory or the record cannot be read (the admission that follows refuses on an
/// unreadable record).
pub(crate) fn held_in(state: Option<&Path>) -> std::collections::BTreeSet<u64> {
    state
        .and_then(|state| read(state).ok())
        .map(|snapshot| {
            snapshot
                .devices
                .into_iter()
                .filter(|(_, sample)| sample.held_since.is_some())
                .map(|(device, _)| device)
                .collect()
        })
        .unwrap_or_default()
}

/// The device a path lies on (a folder not made yet lies on that of its nearest existing
/// parent), `None` when it cannot be read.
pub(crate) fn path_device(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        path.ancestors()
            .find_map(|dir| fs::metadata(dir).ok())
            .map(|meta| meta.dev())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}
