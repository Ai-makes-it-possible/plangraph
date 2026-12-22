//! The owner's CPU budget: the presence state machine, the budget file the watcher publishes
//! and the core count builds read from it. See `docs/host-tools.md`, "Owner CPU limit".
use crate::run::record_io::atomic_write_private_in_existing_dir;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

/// Cores while the owner is at the machine, or when that cannot be told.
pub const PRESENT_CORES: usize = 6;
/// Cores once the owner has been idle for `AWAY_IDLE_SECS`.
pub const AWAY_CORES: usize = 24;
pub const AWAY_IDLE_SECS: u64 = 30 * 60;
/// Silence from the probe after which the owner counts as present.
pub const SAMPLE_TIMEOUT: Duration = Duration::from_secs(20);
/// A tick gap, or a wall clock drifting this far from the monotonic one, means sleep or a stall.
const CLOCK_JUMP: Duration = Duration::from_secs(10);
/// A budget file older than this is no longer maintained.
const STALE_SECS: u64 = 20;
/// Cores behind one concurrent check build.
const CORES_PER_BUILD_PLACE: usize = 6;
pub const FILE_NAME: &str = "plangraph-cpu-budget.json";
/// Replaces `/run/user/<uid>` as the budget file's directory.
pub const RUNTIME_DIR_ENV: &str = "PG_OWNER_CPU_RUNTIME_DIR";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum State {
    #[default]
    Present,
    Away,
}

impl State {
    /// The budget of this state, before clamping to the online CPUs.
    pub fn cores(self) -> usize {
        match self {
            State::Present => PRESENT_CORES,
            State::Away => AWAY_CORES,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            State::Present => "PRESENT",
            State::Away => "AWAY",
        }
    }
}

/// One reading of both clocks, supplied by the caller.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub mono: Duration,
    pub wall: Duration,
}

/// PRESENT until a valid sample shows the owner idle; every doubt returns to PRESENT.
#[derive(Debug, Default)]
pub struct Machine {
    state: State,
    idle_s: Option<u64>,
    reason: String,
    last_sample: Option<Duration>,
    last_tick: Option<Clock>,
}

impl Machine {
    /// Apply one probe reading: the owner's idle seconds, or why there is none.
    pub fn sample(&mut self, now: Clock, sample: &Result<u64, String>) {
        match sample {
            Ok(idle) => {
                self.last_sample = Some(now.mono);
                self.idle_s = Some(*idle);
                (self.state, self.reason) = if *idle >= AWAY_IDLE_SECS {
                    (State::Away, "idle".into())
                } else {
                    (State::Present, "input".into())
                };
            }
            Err(reason) => self.narrow(reason),
        }
    }

    /// Advance time. True after a clock jump: samples read before it must be discarded.
    pub fn tick(&mut self, now: Clock) -> bool {
        let jumped = self.last_tick.is_some_and(|last| {
            let mono = now.mono.saturating_sub(last.mono);
            // A wall clock stepping back counts as much as one stepping forward.
            mono > CLOCK_JUMP || now.wall.abs_diff(last.wall + mono) > CLOCK_JUMP
        });
        self.last_tick = Some(now);
        if jumped {
            self.narrow("clock_jump");
        } else if self.state == State::Away
            && self
                .last_sample
                .is_none_or(|last| now.mono.saturating_sub(last) >= SAMPLE_TIMEOUT)
        {
            self.narrow("no_sample");
        }
        jumped
    }

    /// Back to PRESENT, forgetting the last reading.
    pub fn narrow(&mut self, reason: &str) {
        self.state = State::Present;
        self.reason = reason.to_owned();
        self.idle_s = None;
        self.last_sample = None;
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn cores(&self) -> usize {
        self.state.cores()
    }

    pub fn reason(&self) -> &str {
        if self.reason.is_empty() {
            "start"
        } else {
            &self.reason
        }
    }

    pub fn idle_s(&self) -> Option<u64> {
        self.idle_s
    }
}

/// The boot and process that wrote a budget; the file holds for that pair only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Writer {
    pub boot: String,
    pub pid: u32,
    pub start: u64,
}

impl Writer {
    /// The process `pid` of this boot; `None` once it is gone.
    pub fn of(pid: u32) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            let proc = Path::new("/proc");
            let boot = fs::read_to_string(proc.join("sys/kernel/random/boot_id")).ok()?;
            Some(Writer {
                boot: boot.trim().to_owned(),
                pid,
                start: crate::run::group_unix::proc_start_time(proc, pid)?,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pid;
            None
        }
    }

    pub fn this_process() -> Self {
        Self::of(std::process::id()).unwrap_or_default()
    }
}

/// Seconds since boot, suspend included, on a clock that no time step moves.
pub fn boot_secs() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: the kernel writes one timespec into the valid value passed.
        if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) } == 0 {
            return u64::try_from(time.tv_sec).unwrap_or_default();
        }
    }
    0
}

/// What the watcher publishes for builds. `at` is `boot_secs` at the writing.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Budget {
    pub cores: usize,
    pub present_cores: usize,
    pub state: State,
    pub idle_s: Option<u64>,
    pub reason: String,
    pub at: u64,
    pub writer: Writer,
}

impl Budget {
    /// Replace the file atomically; its directory must exist.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        atomic_write_private_in_existing_dir(path, &bytes)
    }
}

/// The core cap the file at `path` sets; `None` when there is no file (an unmanaged host).
pub fn cap_from(path: &Path, now: u64) -> Option<usize> {
    // Opening a pipe would block until someone writes to it.
    let bytes = match fs::metadata(path).and_then(|found| {
        if found.is_file() {
            fs::read(path)
        } else {
            Err(io::Error::other("not a file"))
        }
    }) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => return Some(PRESENT_CORES),
    };
    let Ok(budget) = serde_json::from_slice::<Budget>(&bytes) else {
        return Some(PRESENT_CORES);
    };
    let fresh = now
        .checked_sub(budget.at)
        .is_some_and(|age| age <= STALE_SECS)
        && Writer::of(budget.writer.pid).as_ref() == Some(&budget.writer);
    let cores = if fresh {
        budget.cores
    } else {
        budget.present_cores
    };
    Some(cores.max(1))
}

/// The directory of the budget file: the override, else the account's runtime directory.
pub fn runtime_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(RUNTIME_DIR_ENV).filter(|dir| !dir.is_empty()) {
        return Some(dir.into());
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        Some(PathBuf::from(format!("/run/user/{uid}")))
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// The cap in force on this host now; `None` on an unmanaged host.
pub fn current_cap() -> Option<usize> {
    cap_from(&runtime_dir()?.join(FILE_NAME), boot_secs())
}

/// The CPUs a build may plan for: the process's affinity, at most the published budget.
pub fn available_cores() -> io::Result<usize> {
    let own = std::thread::available_parallelism()?.get();
    Ok(current_cap().map_or(own, |cap| own.min(cap)))
}

/// Concurrent check builds a budget carries: one at 6 cores, four at 24.
pub fn build_places(cores: usize) -> usize {
    (cores / CORES_PER_BUILD_PLACE).max(1)
}

/// Bound a Cargo pool to the build places plus slot zero, which belongs to the writers.
pub fn cap_pool_slots_for(slots: usize, cap: Option<usize>) -> usize {
    cap.map_or(slots, |cores| slots.min(build_places(cores) + 1))
}

/// `cap_pool_slots_for` under the cap in force now.
pub fn cap_pool_slots(slots: usize) -> usize {
    cap_pool_slots_for(slots, current_cap())
}

#[cfg(test)]
#[path = "cpu_budget_tests.rs"]
mod tests;
