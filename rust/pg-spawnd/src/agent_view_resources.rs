//! How full this computer is: what is in use on it, and how far the spawner's own gates let
//! that use go. Every number that cannot be measured or looked up is null, never zero.
use crate::{native_writer::DISK_FLOOR_GB, native_writer_policy as policy};
use pg_worker_core::{
    disk_runtime::{disk_space, DiskSpace},
    host_probe::HostProbe,
    host_profile::HostProfile,
    host_projection::config_dir,
    hosts::HostRegistry,
    settings_receipt::{Receipt, FIELD, REGISTRY},
    work_disks,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Instant,
};

const GIB: f64 = 1_073_741_824.0;

/// One decimal place: finer steps say nothing about how full a computer is.
fn tenth(number: f64) -> f64 {
    (number * 10.0).round() / 10.0
}

/// Bytes as GiB with one decimal.
pub(super) fn gib(bytes: u64) -> f64 {
    tenth(bytes as f64 / GIB)
}

/// The environment variable `name`, when it says something.
fn set(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

/// What the registry and the host profile say about this computer.
pub(super) struct Configured {
    registry: Value,
    name: Option<String>,
    row: Option<Value>,
    receipt: Option<Receipt>,
    /// The trusted product checkout of the registry's `self`, where the host profiles are.
    checkout: Option<PathBuf>,
    /// The drive variables, asked for once although two sections read them.
    held: OnceLock<BTreeMap<String, String>>,
}

impl Configured {
    /// Read the registry that admission reads; a missing or broken one configures nothing.
    pub(super) fn read(home: &Path, capture_receipts: bool) -> Self {
        Self::read_from(
            home,
            &config_dir(home),
            set("PLANGRAPH_HOST_NAME"),
            capture_receipts,
        )
    }

    /// `read` with the configuration folder and the host name that the variables would give.
    pub(super) fn read_from(
        home: &Path,
        config: &Path,
        name: Option<String>,
        capture_receipts: bool,
    ) -> Self {
        let text = fs::read_to_string(config.join(REGISTRY)).unwrap_or_default();
        let registry: Value = serde_json::from_str(&text).unwrap_or_default();
        let name = name.or_else(|| registry["self"].as_str().map(str::to_owned));
        let row = name
            .as_deref()
            .and_then(|name| policy::host_row(&registry, name))
            .cloned();
        let checkout = policy::trusted_checkout(&registry, home);
        let receipt = capture_receipts
            .then(|| {
                let trusted = HostRegistry::from_json_str(&text).ok()?;
                let row = row
                    .as_ref()
                    .filter(|row| row["id"] == trusted.self_host().id)?;
                Receipt::registry(row, chrono::Utc::now().timestamp())
            })
            .flatten();
        Self {
            registry,
            name,
            row,
            receipt,
            checkout,
            held: OnceLock::new(),
        }
    }

    /// This computer's registry id.
    fn id(&self) -> Option<&str> {
        self.row.as_ref()?["id"].as_str()
    }

    /// This computer's host profile in the trusted checkout.
    fn profile(&self) -> Option<HostProfile> {
        let (at, id) = self.checkout.as_deref().zip(self.id())?;
        let profile = HostProfile::load(&HostProfile::path_in(at, id)).ok()?;
        (profile.host == id).then_some(profile)
    }

    /// The drive variables that this computer's host profile generates for its units.
    fn profiled_drives(&self, home: &Path) -> BTreeMap<String, String> {
        self.profile()
            .map(|profile| profile.env(&home.to_string_lossy(), 0, &|_| None))
            .unwrap_or_default()
    }

    /// The Windows drive, as `D:`, that holds the disk mounted at `mount`: the profile names
    /// the file behind a disk of a Linux inside Windows, and of no other disk.
    fn windows_drive(&self, mount: &Path) -> Option<String> {
        let drives = self.profile()?.drives;
        let disk = drives
            .into_iter()
            .find(|d| Path::new(&d.path) == mount)?
            .wsl?;
        let letter = disk.vhdx.chars().next()?.to_ascii_uppercase();
        Some(format!("{letter}:"))
    }
}

/// What the sections of one measurement read from.
pub(super) struct Sources {
    pub(super) host: Configured,
    pub(super) probe: Option<HostProbe>,
    pub(super) home: PathBuf,
    pub(super) state: PathBuf,
    /// By when the programs that a section runs have ended.
    pub(super) until: Instant,
}

/// Takes what a section has read before a step that may hang.
pub(super) type Early<'a> = dyn Fn(Value) + 'a;

/// The load at which the check dispatcher stops placing builds here, as a number of cores.
fn cores(from: &Sources, early: &Early) -> Value {
    let checkout = from.host.checkout.as_deref().unwrap_or(Path::new("."));
    let probe = from.probe.as_ref();
    let used = probe.and_then(|probe| probe.load1).map(tenth);
    let total = probe.map(|probe| probe.cpus);
    early(json!({"used":used,"allowed":null,"total":total}));
    // The threshold comes from a profile file of the checkout.
    let allowed = from.host.id().zip(probe).map(|(id, probe)| {
        tenth(probe.cpus as f64 * HostProfile::placement_cpu_threshold(checkout, id, None))
    });
    json!({"used":used,"allowed":allowed,"total":total})
}

/// The dispatcher and the spawner keep `mem_floor_mb` of the memory free.
fn memory(from: &Sources, _: &Early) -> Value {
    let floor = from
        .host
        .row
        .as_ref()
        .and_then(|row| row["caps"]["mem_floor_mb"].as_u64());
    let gib = |mb: u64| tenth(mb as f64 / 1024.0);
    let probe = from.probe.as_ref();
    let total = probe.map(|probe| probe.mem_total_mb);
    let mut result = json!({
        "used":probe.map(|p| gib(p.mem_total_mb.saturating_sub(p.mem_available_mb))),
        "allowed":total.zip(floor).map(|(total, floor)| gib(total.saturating_sub(floor))),
        "total":total.map(gib),
    });
    if let Some(receipt) = &from.host.receipt {
        result[FIELD] = json!([receipt]);
    }
    result
}

/// The drive variables of a process that has none: the user manager's, else the profile's.
fn held_drives(from: &Sources) -> BTreeMap<String, String> {
    let held = from.host.held.get_or_init(|| {
        let held = work_disks::manager_drive_variables(from.until);
        if held.is_empty() {
            from.host.profiled_drives(&from.home)
        } else {
            held
        }
    });
    held.clone()
}

/// The folders whose disks admission watches: its drive list, else the state directory.
pub(super) fn watched(from: &Sources) -> Vec<PathBuf> {
    let own = work_disks::DRIVE_VARIABLES
        .iter()
        .any(|name| env::var_os(name).is_some());
    let list = if own {
        env::var_os(work_disks::WORKTREE_MOUNTS)
    } else {
        held_drives(from)
            .remove(work_disks::WORKTREE_MOUNTS)
            .map(Into::into)
    };
    match list.filter(|list| !list.is_empty()) {
        Some(list) => env::split_paths(&list).collect(),
        None => vec![from.state.clone()],
    }
}

/// The work drive of the next writer, what admission keeps free on it and its mount, as admission reads
/// both; without a drive list the worktrees stay on the filesystem of the state directory. A
/// process without drive variables takes those of the user manager, else of the host profile.
fn work_drive(from: &Sources) -> io::Result<(DiskSpace, u64, Option<PathBuf>)> {
    let writers = crate::records::unbuilt_writers(&from.state, None).map_err(io::Error::other)?;
    let drive = work_disks::next_writer_drive(
        || held_drives(from),
        &writers,
        |mount| work_disks::mounted_space_before(mount, Some(from.until), None),
    )?;
    if let Some(drive) = drive {
        return Ok((drive.space, drive.required_free, Some(drive.mount)));
    }
    // A state directory that no run has created yet lies on the filesystem of its parent.
    let root = from.state.ancestors().find(|path| path.exists());
    Ok((disk_space(root.unwrap_or(&from.state))?, 0, None))
}

/// The work drive; a writer also needs its start floor free there. A Linux inside Windows
/// also names the Windows drive that limits it.
fn disk(from: &Sources, early: &Early) -> Value {
    let Ok((space, required, mount)) = work_drive(from) else {
        return json!({"used":null,"allowed":null,"total":null});
    };
    let kept = required.max(DISK_FLOOR_GB << 30);
    let mut found = json!({"used":gib(space.total.saturating_sub(space.free)),
        "allowed":gib(space.total.saturating_sub(kept)),"total":gib(space.total)});
    let profiled = from.host.id().is_some() && from.host.checkout.is_some();
    if let Some(mount) = mount.filter(|_| profiled) {
        // The drive comes from a profile file of the checkout.
        early(found.clone());
        if let Some(drive) = from.host.windows_drive(&mount) {
            found["limited_by_drive"] = drive.into();
        }
    }
    found
}

/// The CPUs this process may run on, as writer admission counts them: a CPU quota does not
/// lower the number.
#[cfg(target_os = "linux")]
pub(super) fn affinity() -> Option<u64> {
    // SAFETY: a zeroed cpu_set_t is an empty set, and the call writes at most its size.
    let count = unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(0, std::mem::size_of_val(&set), &mut set) != 0 {
            return None;
        }
        libc::CPU_COUNT(&set)
    };
    u64::try_from(count).ok()
}

#[cfg(not(target_os = "linux"))]
pub(super) fn affinity() -> Option<u64> {
    std::thread::available_parallelism()
        .ok()
        .map(|count| count.get() as u64)
}

/// The fleet writer places: the limit and the count that native writer admission compares.
fn places(from: &Sources, early: &Early) -> Value {
    let host = &from.host;
    // Without this computer's row and a trusted checkout the limiting profile is unknown.
    let profile = host
        .row
        .as_ref()
        .zip(host.checkout.as_ref())
        .and_then(|(row, _)| {
            let mut profile =
                policy::host_profile(&host.registry, host.name.as_deref(), &from.home, None)
                    .ok()??;
            profile["orchestration_only"] = json!(row["orchestration_only"] == true);
            Some(profile)
        });
    let cpus = json!(affinity());
    let total_mb = json!(from.probe.as_ref().map(|probe| probe.mem_total_mb));
    let allowed = profile
        .as_ref()
        .and_then(|profile| policy::writer_places(profile, &cpus, &total_mb));
    // The count reads every run record, so the limit goes ahead of it.
    early(json!({"used":null,"allowed":allowed}));
    // Admission counts no writer where the state folder has no runs folder, and so does this.
    // Without the state folder, or with runs that cannot be listed, the count is unknown.
    let listed = match fs::read_dir(from.state.join("runs")) {
        Ok(_) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound && from.state.is_dir(),
    };
    let used = listed
        .then(|| {
            let request = json!({"profile":profile.unwrap_or_else(|| json!({})),"card":{},
                "places":allowed,"runs":crate::records::read_open_runs(&from.state)});
            policy::decision(&request, "capacity").ok()
        })
        .flatten()
        .map_or(Value::Null, |capacity| capacity[0].clone());
    json!({"used":used,"allowed":allowed})
}

pub(super) type Section = (&'static str, fn(&Sources, &Early) -> Value);
/// The numbers of one computer, each under its name in the inventory.
pub(super) const SECTIONS: [Section; 4] = [
    ("cores", cores),
    ("memory_gb", memory),
    ("disk_gb", disk),
    ("places", places),
];

/// What one measurement reads: the numbers and the list of disks.
pub(super) const MEASURED: [Section; 5] = [
    SECTIONS[0],
    SECTIONS[1],
    SECTIONS[2],
    SECTIONS[3],
    ("disks", super::agent_view_disks::section),
];

/// Put what one measurement found into the entry of this computer. Disks that are missing
/// are named like a number that is.
pub(super) fn enter(
    host: &mut Value,
    mut numbers: Value,
    drive: Option<String>,
    mut late: Vec<Value>,
) {
    let disks = numbers
        .as_object_mut()
        .and_then(|numbers| numbers.remove("disks"))
        .unwrap_or_default();
    let settings = numbers
        .as_object_mut()
        .and_then(|numbers| numbers.remove(FIELD));
    if let Some(settings) = settings {
        host[FIELD] = settings;
    }
    if disks.is_null() {
        let why = late
            .first()
            .map_or_else(|| json!("unreadable"), |late| late["reason"].clone());
        late.push(json!({"source":"disks","reason":why}));
    }
    host["resources"] = numbers;
    host["disks"] = disks;
    if let Some(drive) = drive {
        host["limited_by_drive"] = json!(drive);
    }
    if let Some(failed) = host["failed_sources"].as_array_mut() {
        failed.extend(late);
    }
}
