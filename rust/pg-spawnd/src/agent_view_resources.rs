//! How full this computer is: what is in use on it, and how far the spawner's own gates let
//! that use go. Every number that cannot be measured or looked up is null, never zero.
//!
//! The measurement runs in a process of its own under one time limit, so that a file system
//! that hangs costs neither the agent rows nor the answer of this computer.
use super::agent_view::read;
use crate::{native_writer::DISK_FLOOR_GB, native_writer_policy as policy};
use pg_worker_core::{
    disk_runtime::{disk_space, DiskSpace},
    host_probe::{probe_load_optional, HostProbe},
    host_profile::HostProfile,
    work_disks,
};
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const GIB: f64 = 1_073_741_824.0;
/// What the whole measurement may take.
const LIMIT: Duration = Duration::from_secs(3);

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

    /// The drive variables that this computer's host profile generates for its units.
    fn profiled_drives(&self, home: &Path) -> BTreeMap<String, String> {
        self.checkout
            .as_deref()
            .zip(self.id())
            .and_then(|(at, id)| {
                let profile = HostProfile::load(&HostProfile::path_in(at, id)).ok()?;
                (profile.host == id).then(|| profile.env(&home.to_string_lossy(), 0, &|_| None))
            })
            .unwrap_or_default()
    }
}

/// What a section of the measurement reads from.
struct Sources {
    host: Configured,
    probe: Option<HostProbe>,
    home: PathBuf,
    state: PathBuf,
    until: Instant,
}

/// The load at which the check dispatcher stops placing builds here, as a number of cores.
fn cores(from: &Sources) -> Value {
    let checkout = from.host.checkout.as_deref().unwrap_or(Path::new("."));
    let probe = from.probe.as_ref();
    let allowed = from.host.id().zip(probe).map(|(id, probe)| {
        tenth(probe.cpus as f64 * HostProfile::placement_cpu_threshold(checkout, id, None))
    });
    json!({"used":probe.and_then(|probe| probe.load1).map(tenth),"allowed":allowed,
        "total":probe.map(|probe| probe.cpus)})
}

/// The dispatcher and the spawner keep `mem_floor_mb` of the memory free.
fn memory(from: &Sources) -> Value {
    let floor = from
        .host
        .row
        .as_ref()
        .and_then(|row| row["caps"]["mem_floor_mb"].as_u64());
    let gib = |mb: u64| tenth(mb as f64 / 1024.0);
    let probe = from.probe.as_ref();
    let total = probe.map(|probe| probe.mem_total_mb);
    json!({
        "used":probe.map(|p| gib(p.mem_total_mb.saturating_sub(p.mem_available_mb))),
        "allowed":total.zip(floor).map(|(total, floor)| gib(total.saturating_sub(floor))),
        "total":total.map(gib),
    })
}

/// The work drive of the next writer and what admission keeps free on it, as admission reads
/// both; without a drive list the worktrees stay on the filesystem of the state directory.
fn work_drive(from: &Sources) -> io::Result<(DiskSpace, u64)> {
    let drive = work_disks::next_writer_drive(
        || from.host.profiled_drives(&from.home),
        |mount| work_disks::mounted_space_before(mount, Some(from.until), None),
    )?;
    if let Some(drive) = drive {
        return Ok((drive.space, drive.required_free));
    }
    // A state directory that no run has created yet lies on the filesystem of its parent.
    let root = from.state.ancestors().find(|path| path.exists());
    Ok((disk_space(root.unwrap_or(&from.state))?, 0))
}

/// The work drive; a writer also needs its start floor free there.
fn disk(from: &Sources) -> Value {
    let drive = work_drive(from).ok();
    let used = drive.map(|(space, _)| gib(space.total.saturating_sub(space.free)));
    let allowed = drive.map(|(space, required)| {
        gib(space
            .total
            .saturating_sub(required.max(DISK_FLOOR_GB << 30)))
    });
    json!({"used":used,"allowed":allowed,"total":drive.map(|(space, _)| gib(space.total))})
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
fn places(from: &Sources) -> Value {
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
    // Admission counts no writer where the state folder has no runs folder, and so does this.
    // Without the state folder, or with runs that cannot be listed, the count is unknown.
    let listed = match fs::read_dir(from.state.join("runs")) {
        Ok(_) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound && from.state.is_dir(),
    };
    let used = listed
        .then(|| {
            let request = json!({"profile":profile.unwrap_or_else(|| json!({})),"card":{},
                "places":allowed,"runs":crate::records::read_runs(&from.state)});
            policy::decision(&request, "capacity").ok()
        })
        .flatten()
        .map_or(Value::Null, |capacity| capacity[0].clone());
    json!({"used":used,"allowed":allowed})
}

type Section = (&'static str, fn(&Sources) -> Value);
const SECTIONS: [Section; 4] = [
    ("cores", cores),
    ("memory_gb", memory),
    ("disk_gb", disk),
    ("places", places),
];

/// The measuring process: print each section as one line as soon as it is known, until the
/// time limit. A section that hangs holds back only itself.
pub(super) fn report(home: &Path, state: &Path, out: &mut dyn Write) -> Result<(), String> {
    let until = Instant::now() + LIMIT;
    let (sender, lines) = mpsc::channel();
    for (name, measure) in SECTIONS {
        let (sender, home, state) = (sender.clone(), home.to_owned(), state.to_owned());
        thread::spawn(move || {
            let from = Sources {
                host: Configured::read(&home),
                probe: probe_load_optional("local", Path::new("/proc")).ok(),
                home,
                state,
                until,
            };
            let _ = sender.send(json!({name: measure(&from)}));
        });
    }
    drop(sender);
    while let Ok(line) = lines.recv_timeout(until.saturating_duration_since(Instant::now())) {
        writeln!(out, "{line}")
            .and_then(|()| out.flush())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// A measurement under way.
pub(super) struct Measurement {
    lines: mpsc::Receiver<String>,
    process: Option<Child>,
    until: Instant,
}

/// Start measuring this computer in a process of its own.
pub(super) fn start(state: &Path) -> Measurement {
    let until = Instant::now() + LIMIT;
    let mut process = env::current_exe()
        .and_then(|program| {
            Command::new(program)
                .args(["agents-view", "--measure", "--state"])
                .arg(state)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        })
        .ok();
    let (sender, lines) = mpsc::channel();
    if let Some(stdout) = process.as_mut().and_then(|child| child.stdout.take()) {
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
    }
    Measurement {
        lines,
        process,
        until,
    }
}

impl Measurement {
    /// The numbers that arrived within the time limit; what is late is null.
    pub(super) fn finish(self) -> Value {
        let mut found = Map::new();
        while let Ok(line) = self
            .lines
            .recv_timeout(self.until.saturating_duration_since(Instant::now()))
        {
            if let Ok(Value::Object(section)) = serde_json::from_str(&line) {
                found.extend(section);
            }
        }
        if let Some(mut process) = self.process {
            // A process stuck in a file system call cannot be waited for.
            let _ = process.kill();
            let _ = process.try_wait();
        }
        super::agent_view_projection::resources(&Value::Object(found))
    }
}
