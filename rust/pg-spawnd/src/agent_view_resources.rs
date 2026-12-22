//! How full this computer is: what is in use on it, and how far the spawner's own gates let
//! that use go. Every number that cannot be measured or looked up is null, never zero.
use super::agent_view::read;
use crate::{native_writer::DISK_FLOOR_GB, native_writer_policy as policy};
use pg_worker_core::{
    disk_runtime::disk_space,
    host_probe::{probe_load_optional, HostProbe},
    host_profile::{DriveRole, HostProfile},
};
use serde_json::{json, Value};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

const GIB: f64 = 1_073_741_824.0;

/// One decimal place: finer steps say nothing about how full a computer is.
fn tenth(number: f64) -> f64 {
    (number * 10.0).round() / 10.0
}

/// Bytes as GiB with one decimal.
fn gib(bytes: u64) -> f64 {
    tenth(bytes as f64 / GIB)
}

/// The environment variable `name`, when it says something.
fn set(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

/// What the registry and the host profile say about this computer.
struct Configured {
    registry: Value,
    name: Option<String>,
    row: Option<Value>,
    /// The trusted product checkout of the registry's `self`, where the host profiles are.
    checkout: Option<PathBuf>,
}

impl Configured {
    /// Read the registry that admission reads; a missing or broken one configures nothing.
    fn read(home: &Path) -> Self {
        let config = set("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
        let registry = read(&config.join("plangraph/hosts.json")).unwrap_or_default();
        let name =
            set("PLANGRAPH_HOST_NAME").or_else(|| registry["self"].as_str().map(str::to_owned));
        let row = name
            .as_deref()
            .and_then(|name| policy::host_row(&registry, name))
            .cloned();
        let checkout = policy::trusted_checkout(&registry, home);
        Self {
            registry,
            name,
            row,
            checkout,
        }
    }

    /// This computer's registry id.
    fn id(&self) -> Option<&str> {
        self.row.as_ref()?["id"].as_str()
    }
}

/// The load at which the check dispatcher stops placing builds here, as a number of cores.
fn cores(host: &Configured, probe: Option<&HostProbe>) -> Value {
    let checkout = host.checkout.as_deref().unwrap_or(Path::new("."));
    let allowed = host.id().zip(probe).map(|(id, probe)| {
        tenth(probe.cpus as f64 * HostProfile::placement_cpu_threshold(checkout, id, None))
    });
    json!({"used":probe.and_then(|probe| probe.load1).map(tenth),"allowed":allowed,
        "total":probe.map(|probe| probe.cpus)})
}

/// The dispatcher and the spawner keep `mem_floor_mb` of the memory free.
fn memory(host: &Configured, probe: Option<&HostProbe>) -> Value {
    let floor = host
        .row
        .as_ref()
        .and_then(|row| row["caps"]["mem_floor_mb"].as_u64());
    let gib = |mb: u64| tenth(mb as f64 / 1024.0);
    let total = probe.map(|probe| probe.mem_total_mb);
    json!({
        "used":probe.map(|p| gib(p.mem_total_mb.saturating_sub(p.mem_available_mb))),
        "allowed":total.zip(floor).map(|(total, floor)| gib(total.saturating_sub(floor))),
        "total":total.map(gib),
    })
}

/// The floor of the profiled drive that holds `root`, never below the writer's start floor.
fn disk_floor_gib(host: &Configured, home: &Path, root: &Path) -> u64 {
    let profile = host
        .checkout
        .as_deref()
        .zip(host.id())
        .and_then(|(at, id)| HostProfile::load(&HostProfile::path_in(at, id)).ok());
    profile
        .iter()
        .flat_map(|profile| &profile.drives)
        .filter(|drive| drive.roles.contains(&DriveRole::Worktree))
        .map(|drive| (policy::expand_home(&drive.path, home), drive.min_free_gb))
        .filter(|(path, _)| root.starts_with(path))
        .max_by_key(|(path, _)| path.as_os_str().len())
        .map_or(DISK_FLOOR_GB, |(_, floor)| floor.max(DISK_FLOOR_GB))
}

/// The filesystem that the worktrees of this computer are written to.
fn disk(host: &Configured, home: &Path, state: &Path) -> Value {
    let root = host
        .row
        .as_ref()
        .and_then(|row| row["repos"]["plangraph"]["worktrees_root"].as_str())
        .map_or_else(|| state.to_owned(), |root| policy::expand_home(root, home));
    // A root that no run has created yet lies on the filesystem of its nearest parent.
    let space = root
        .ancestors()
        .find(|path| path.exists())
        .and_then(|path| disk_space(path).ok());
    let floor = disk_floor_gib(host, home, &root) << 30;
    json!({
        "used":space.map(|space| gib(space.total.saturating_sub(space.free))),
        "allowed":space.map(|space| gib(space.total.saturating_sub(floor))),
        "total":space.map(|space| gib(space.total)),
    })
}

/// The CPUs this process may run on, as writer admission counts them: a CPU quota does not
/// lower the number.
#[cfg(target_os = "linux")]
fn affinity() -> Option<u64> {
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
fn affinity() -> Option<u64> {
    std::thread::available_parallelism()
        .ok()
        .map(|count| count.get() as u64)
}

/// The fleet writer places: the limit and the count that native writer admission compares.
fn places(host: &Configured, probe: Option<&HostProbe>, home: &Path, state: &Path) -> Value {
    let profile = policy::host_profile(&host.registry, host.name.as_deref(), home, None)
        .ok()
        .flatten()
        .map(|mut profile| {
            let orchestrates = host
                .row
                .as_ref()
                .is_some_and(|row| row["orchestration_only"] == true);
            profile["orchestration_only"] = json!(orchestrates);
            profile
        });
    let cpus = json!(affinity());
    let total_mb = json!(probe.map(|probe| probe.mem_total_mb));
    let allowed = profile
        .as_ref()
        .and_then(|profile| policy::writer_places(profile, &cpus, &total_mb));
    // Runs that cannot be listed are not zero runs.
    let listed = match fs::read_dir(state.join("runs")) {
        Ok(_) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    };
    let used = listed
        .then(|| {
            let request = json!({"profile":profile.unwrap_or_else(|| json!({})),"card":{},
                "places":allowed,"state":state.to_str()});
            policy::decision(&request, "capacity").ok()
        })
        .flatten()
        .map_or(Value::Null, |capacity| capacity[0].clone());
    json!({"used":used,"allowed":allowed})
}

/// Measure this computer for the agent inventory.
pub(super) fn measure(home: &Path, state: &Path) -> Value {
    let host = Configured::read(home);
    let probe = probe_load_optional("local", Path::new("/proc")).ok();
    json!({
        "cores":cores(&host, probe.as_ref()),
        "memory_gb":memory(&host, probe.as_ref()),
        "disk_gb":disk(&host, home, state),
        "places":places(&host, probe.as_ref(), home, state),
    })
}
