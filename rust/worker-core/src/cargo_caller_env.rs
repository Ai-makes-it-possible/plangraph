//! The one decision of how a Cargo command of a hand clone, a spawner run, a reader or an upload
//! may start on this host: its place in the build queue, the builds at once, the jobs of each,
//! the environment, or a clear refusal. The callers never spell target, jobs or incremental
//! themselves: what they hold is replaced by this plan.
use crate::rust_build::RustBuild;
use std::{ffi::OsString, path::Path, process::Command};

/// Free space a new build needs on the drive of its target.
pub const FLOOR_GB: u64 = 25;
/// Free space a new build needs on the drive of the host that holds a virtual work drive.
pub const HOST_DRIVE_FLOOR_GB: u64 = 20;
/// Share of the last minute in which all tasks waited on the disk, from which builds are halved.
pub const IO_OVERLOAD: f64 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    HandClone,
    SpawnerRun,
    Reader,
    Upload,
}

/// What the host measures at the moment a build asks to start.
#[derive(Clone, Debug)]
pub struct Facts {
    pub mem_available_gb: u64,
    /// `/proc/pressure/io` `full avg60`.
    pub io_full_avg60: f64,
    pub free_gb: u64,
    pub host_drive_free_gb: Option<u64>,
    pub upload_running: bool,
    pub cores: usize,
    /// Builds running now on the pool of the target.
    pub running: usize,
    pub cap_gb: Option<u64>,
}

impl Facts {
    /// Measure this host for a build whose target folder is `target`.
    pub fn measure(target: &Path, running: usize) -> Self {
        let free_gb = |path: &Path| {
            let mut probe = path;
            while !probe.exists() {
                probe = probe.parent()?;
            }
            crate::disk_runtime::disk_space(probe)
                .ok()
                .map(|space| space.free >> 30)
        };
        let mem_available_gb = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|text| crate::host_probe::parse_meminfo(&text).ok())
            .map_or(u64::MAX, |mem| mem.mem_available_mb >> 10);
        let io_full_avg60 = std::fs::read_to_string("/proc/pressure/io")
            .ok()
            .and_then(|text| io_full_avg60(&text))
            .unwrap_or(0.0);
        Self {
            mem_available_gb,
            io_full_avg60,
            free_gb: free_gb(target).unwrap_or(u64::MAX),
            host_drive_free_gb: host_drive(target).and_then(|drive| free_gb(&drive)),
            upload_running: upload_running(),
            cores: crate::cargo_pool::host_cores(),
            running,
            cap_gb: std::env::var("PLANGRAPH_CARGO_TARGET_CAP_GB")
                .ok()
                .and_then(|cap| cap.trim().parse().ok()),
        }
    }
}

/// `full avg60=` of a `/proc/pressure/io` text.
pub fn io_full_avg60(text: &str) -> Option<f64> {
    text.lines()
        .find_map(|line| line.strip_prefix("full "))?
        .split_whitespace()
        .find_map(|field| field.strip_prefix("avg60="))?
        .parse()
        .ok()
}

/// The drive of the computer that holds a virtual work drive (`/mnt/wsl/pgwork-<letter>`).
fn host_drive(target: &Path) -> Option<std::path::PathBuf> {
    let rest = target.strip_prefix("/mnt/wsl").ok()?;
    let name = rest.components().next()?.as_os_str().to_str()?;
    let letter = name.strip_prefix("pgwork-")?;
    (letter.len() == 1).then(|| Path::new("/mnt").join(letter))
}

/// A push is in flight when its credential helper runs.
fn upload_running() -> bool {
    std::fs::read_dir("/proc").is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            std::fs::read(entry.path().join("cmdline")).is_ok_and(|raw| {
                let text = String::from_utf8_lossy(&raw).replace('\0', " ");
                text.contains("git-credential") && text.contains("push origin")
            })
        })
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Too little room on the drive: wait for space, no build starts.
    DiskFloor { free_gb: u64, needed_gb: u64 },
    /// `cargo test` of whole packages compiles about 290 test programs (29 GB).
    WholePackageTests,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DiskFloor { free_gb, needed_gb } => write!(
                out,
                "disk_low: {free_gb} GB free, a new build needs {needed_gb} GB"
            ),
            Self::WholePackageTests => write!(
                out,
                "refused: cargo test of whole packages builds about 290 test programs (29 GB); name one with --test or --lib"
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// 0 goes before every lane build, 99 is everything else.
    pub class: u8,
    /// Builds of this host at once.
    pub slots: usize,
    pub env: Vec<(String, String)>,
}

/// Builds at once: two, four above 16 GB of free memory, six above 24 GB. An upload in flight
/// keeps it at three, and a disk that is overloaded halves it.
pub fn slots(facts: &Facts) -> usize {
    let mut slots = match facts.mem_available_gb {
        25.. => 6,
        17.. => 4,
        _ => 2,
    };
    if facts.upload_running && slots > 3 {
        slots = 3;
    }
    if facts.io_full_avg60 >= IO_OVERLOAD {
        slots = (slots / 2).max(1);
    }
    slots
}

/// Whether `args` (after `cargo`) compile the tests of whole packages.
fn whole_package_tests(args: &[String]) -> bool {
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .take_while(|arg| *arg != "--")
        .collect();
    let Some(sub) = words.iter().find(|arg| !arg.starts_with(['+', '-'])) else {
        return false;
    };
    matches!(*sub, "test" | "t")
        && !words.iter().any(|arg| {
            [
                "--no-run",
                "--lib",
                "--doc",
                "--test",
                "--bin",
                "--bins",
                "--example",
            ]
            .contains(arg)
                || arg.starts_with("--test=")
        })
}

/// Decide a build. `target` is the folder the caller holds under a lease (a pool slot or the
/// clone's own warm folder); `args` are the arguments after `cargo`.
pub fn plan(
    caller: Caller,
    args: &[String],
    target: &Path,
    facts: &Facts,
    build: &RustBuild,
) -> Result<Plan, Refusal> {
    if caller == Caller::HandClone && whole_package_tests(args) {
        return Err(Refusal::WholePackageTests);
    }
    let floor = |free_gb: u64, needed_gb: u64| {
        (free_gb < needed_gb).then_some(Refusal::DiskFloor { free_gb, needed_gb })
    };
    if let Some(refusal) = floor(facts.free_gb, FLOOR_GB).or_else(|| {
        floor(
            facts.host_drive_free_gb.unwrap_or(u64::MAX),
            HOST_DRIVE_FLOOR_GB,
        )
    }) {
        return Err(refusal);
    }
    let slots = slots(facts);
    let class = if caller == Caller::Upload { 0 } else { 99 };
    let mut env = vec![
        ("CARGO_TARGET_DIR".to_owned(), target.display().to_string()),
        (
            "CARGO_BUILD_JOBS".to_owned(),
            build.jobs(facts.cores, facts.running).to_string(),
        ),
        (
            "CARGO_INCREMENTAL".to_owned(),
            build.incremental_flag().to_owned(),
        ),
    ];
    if let Some(cap) = facts.cap_gb {
        env.push(("PLANGRAPH_CARGO_TARGET_CAP_GB".to_owned(), cap.to_string()));
    }
    Ok(Plan { class, slots, env })
}

/// The three variables that name a build folder, for callers that fill an environment.
pub fn target_vars(target: &Path) -> [(&'static str, OsString); 3] {
    let value = target.as_os_str().to_owned();
    [
        ("CARGO_TARGET_DIR", value.clone()),
        ("CARGO_BUILD_BUILD_DIR", value.clone()),
        ("PLANGRAPH_CARGO_TARGET_DIR", value),
    ]
}

/// Tell children which primary target the host placed, beside the leased folder.
pub fn set_primary(command: &mut Command, primary: &Path) {
    command.env("PLANGRAPH_CARGO_TARGET_DIR", primary);
}

/// Put the leased folder on a command: Cargo's target and build folders.
pub fn set_target(command: &mut Command, target: &Path) {
    for (key, value) in target_vars(target).into_iter().take(2) {
        command.env(key, value);
    }
}

/// Decide a build that asks to start and put the result on `command`: the leased folder, the
/// host's jobs and incremental mode, and the cap. An error is the refusal, ready to show.
pub fn apply(
    command: &mut Command,
    caller: Caller,
    args: &[String],
    target: &Path,
    running: usize,
) -> Result<(), String> {
    // The pin of a code caller is admitted by `disk_pressure` before it exists, which holds the
    // disk floor of its drive; the floor of `plan` is the one of a bare `cargo` start.
    let facts = Facts {
        free_gb: u64::MAX,
        host_drive_free_gb: None,
        ..Facts::measure(target, running)
    };
    apply_with(command, caller, args, target, &facts)
}

/// `apply` with the host's facts given.
pub fn apply_with(
    command: &mut Command,
    caller: Caller,
    args: &[String],
    target: &Path,
    facts: &Facts,
) -> Result<(), String> {
    let build = RustBuild::current();
    plan(caller, args, target, facts, &build).map_err(|refusal| refusal.to_string())?;
    set_target(command, target);
    build.apply(command, build.jobs(facts.cores, facts.running));
    if let Some(cap) = facts.cap_gb {
        command.env("PLANGRAPH_CARGO_TARGET_CAP_GB", cap.to_string());
    }
    Ok(())
}

/// The shell text that names the folder of a remote build for Cargo and for plangraph children.
pub fn shell_exports(target: &str) -> String {
    format!("export CARGO_TARGET_DIR={target}\nexport {FORWARD_TARGET}\n")
}

/// Hands the folder Cargo builds in to plangraph children that resolve it themselves.
pub const FORWARD_TARGET: &str = "PLANGRAPH_CARGO_TARGET_DIR=\"$CARGO_TARGET_DIR\"";
