//! The owner's CPU budget: the presence state machine, the budget file the watcher publishes
//! and the core count builds read from it. See `docs/host-tools.md`, "Owner CPU limit".
use crate::run::record_io::atomic_write_private_in_existing_dir;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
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
            let wall = now.wall.abs_diff(last.wall);
            mono > CLOCK_JUMP || wall.abs_diff(mono) > CLOCK_JUMP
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

/// What the watcher publishes for builds. `at` is Unix seconds.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Budget {
    pub cores: usize,
    pub present_cores: usize,
    pub state: State,
    pub idle_s: Option<u64>,
    pub reason: String,
    pub at: u64,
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
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => return Some(PRESENT_CORES),
    };
    let Ok(budget) = serde_json::from_slice::<Budget>(&bytes) else {
        return Some(PRESENT_CORES);
    };
    let fresh = budget.at.abs_diff(now) <= STALE_SECS;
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

/// Unix seconds now.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// The cap in force on this host now; `None` on an unmanaged host.
pub fn current_cap() -> Option<usize> {
    cap_from(&runtime_dir()?.join(FILE_NAME), unix_now())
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
