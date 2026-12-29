//! Whether the process or unit behind an inventory record is alive now.
use pg_worker_core::{
    run::record::is_terminal_status,
    slots::{GroupLiveness, GroupState, ProcessState},
};
use serde_json::Value;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Of the records of one session a live one counts before one that proves nothing, by this
/// order of declaration. A record that is over (`Dead`) gets no row and hides none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Life {
    Alive,
    Dead,
    Unknown,
}

#[derive(Clone, Copy)]
pub(super) enum Source {
    Run,
    Session,
    ClaudeJob,
    Lane,
}

/// One record that was read, with what its processes prove about it.
pub(super) struct Found {
    pub(super) kind: Source,
    pub(super) path: PathBuf,
    pub(super) record: Value,
    pub(super) life: Life,
}

/// The record itself says that it is over.
pub(super) fn ended(record: &Value) -> bool {
    let word = record["state"]
        .as_str()
        .or_else(|| record["status"].as_str())
        .unwrap_or_default();
    !record["stopped_ts"].is_null()
        || record
            .get("ended")
            .is_some_and(|v| !v.is_null() && v != false && v != 0 && v != "")
        || is_terminal_status(word)
        || ["done", "stopped", "exited"].contains(&word)
}

/// The Claude daemon's running workers; `None` when its roster cannot be read.
pub(super) struct Roster(Option<Value>);

#[derive(Clone, Copy)]
pub(super) struct Worker {
    pub(super) pid: u32,
    pub(super) start: Option<u64>,
}

impl Worker {
    pub(super) fn read(record: &Value) -> Option<Self> {
        let pid = u32::try_from(record["pid"].as_u64()?)
            .ok()
            .filter(|pid| *pid > 0)?;
        let start = ["procStart", "pid_start", "start_time"]
            .into_iter()
            .find_map(|key| {
                let value = &record[key];
                value.as_u64().or_else(|| value.as_str()?.parse().ok())
            });
        Some(Self { pid, start })
    }

    pub(super) fn compare_start(self, found: u64) -> Life {
        match self.start {
            Some(start) if found == start => Life::Alive,
            Some(start) if found > start => Life::Dead,
            _ => Life::Unknown,
        }
    }

    pub(super) fn life(self) -> Life {
        if exited(self.pid) {
            return Life::Dead;
        }
        #[cfg(target_os = "linux")]
        if let Some(found) =
            pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), self.pid)
        {
            return self.compare_start(found);
        }
        Life::Unknown
    }
}

/// The worker map of a roster; any other form is invalid data.
fn workers(path: &Path) -> io::Result<Value> {
    let mut roster: Value = serde_json::from_slice(&fs::read(path)?)?;
    roster
        .get_mut("workers")
        .filter(|workers| workers.is_object())
        .map(Value::take)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "expected a worker map"))
}

/// A process that has exited is over even while nobody has reaped it.
fn exited(pid: u32) -> bool {
    #[cfg(unix)]
    return pg_spawnd::unix_process::pid_gone(pid, None);
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

impl Roster {
    /// The second value says why a roster that is there cannot be used; a host without one
    /// has no daemon.
    pub(super) fn read(home: &Path) -> (Self, Option<io::Error>) {
        match workers(&home.join(".claude/daemon/roster.json")) {
            Ok(workers) => (Self(Some(workers)), None),
            Err(error) => {
                let broken = error.kind() != io::ErrorKind::NotFound;
                (Self(None), broken.then_some(error))
            }
        }
    }

    pub(super) fn worker(&self, job: Option<&str>) -> Option<Worker> {
        Worker::read(self.0.as_ref()?.get(job?)?)
    }

    pub(super) fn session_worker(&self, session: Option<&str>) -> Option<Worker> {
        let session = session?;
        let mut matches = self
            .0
            .as_ref()?
            .as_object()?
            .values()
            .filter(|worker| worker["sessionId"] == session);
        let worker = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Worker::read(worker)
    }

    /// A launcher session expects a roster entry once there is a readable roster.
    fn life(&self, job: Option<&str>, session: Option<&str>) -> Life {
        self.worker(job)
            .or_else(|| self.session_worker(session))
            .map(Worker::life)
            .unwrap_or_else(|| {
                if self.0.is_some() {
                    Life::Dead
                } else {
                    Life::Unknown
                }
            })
    }
}

fn host_probe() -> Option<Box<dyn GroupLiveness>> {
    #[cfg(target_os = "linux")]
    return Some(Box::new(pg_worker_core::slots::LinuxLiveness::host()));
    #[cfg(windows)]
    return Some(Box::new(pg_worker_core::slots::JobLiveness));
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

/// Any live identity or group member proves life; death needs every probe to prove it.
fn recorded(record: &Value) -> Life {
    let Some(probe) = host_probe() else {
        return Life::Unknown;
    };
    let (mut dead, mut unknown) = (false, false);
    if let Some(group) = record["proc"]["group"].as_str() {
        match probe.group_state(group) {
            GroupState::Live(_) => return Life::Alive,
            GroupState::Empty | GroupState::Gone => dead = true,
            GroupState::Unknown => unknown = true,
        }
    }
    for (identity, pid, start) in [
        (&record["proc"], "pid", "start_time"),
        (record, "pid", "pid_start"),
        (record, "supervisor_pid", "supervisor_pid_start"),
        (&record["external_owner"], "pid", "start"),
        (&record["external_child"], "pid", "start"),
    ] {
        let Some(pid) = identity[pid]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid > 0)
        else {
            continue;
        };
        let life = match identity[start].as_u64() {
            _ if exited(pid) => Life::Dead,
            Some(start) => match probe.process_state(pid, start) {
                ProcessState::Alive => Life::Alive,
                ProcessState::Dead => Life::Dead,
                ProcessState::Unknown => Life::Unknown,
            },
            // Without its start time a process is only ever proven gone, never alive.
            None => Life::Unknown,
        };
        match life {
            Life::Alive => return Life::Alive,
            Life::Dead => dead = true,
            Life::Unknown => unknown = true,
        }
    }
    if dead && !unknown {
        Life::Dead
    } else {
        Life::Unknown
    }
}

/// What recorded identities and the roster tell us before the process scan is considered.
pub(super) fn life(source: Source, record: &Value, roster: &Roster) -> Life {
    match source {
        // The inventory checks process evidence before it uses a job's terminal state.
        Source::ClaudeJob => Life::Unknown,
        _ if ended(record) => Life::Dead,
        Source::Run | Source::Lane => recorded(record),
        Source::Session => match record["session_id"].as_str() {
            Some(session) => roster.life(record["job_id"].as_str(), Some(session)),
            None => recorded(record),
        },
    }
}
