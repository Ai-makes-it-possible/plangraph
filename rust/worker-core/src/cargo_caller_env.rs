//! The one decision of how a Cargo command of a hand clone, a spawner run, a reader or an upload
//! may start on this host: its place in the build queue, the builds at once, the jobs of each,
//! the environment, or a clear refusal. The callers never spell target, jobs or incremental
//! themselves: what they hold is replaced by this plan.
use crate::rust_build::RustBuild;
use std::path::Path;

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
    pub cap_gb: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Too little room on the drive: wait for space, no build starts.
    DiskFloor { free_gb: u64, needed_gb: u64 },
    /// `cargo test` of whole packages compiles about 290 test programs (29 GB).
    WholePackageTests,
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
            build.jobs(facts.cores, slots).to_string(),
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
