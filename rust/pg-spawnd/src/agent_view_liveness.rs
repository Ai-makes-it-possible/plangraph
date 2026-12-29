//! Whether the process or unit behind an inventory record is alive now.
use crate::agent_view_processes::Running;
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
    pub(super) worker: Option<usize>,
}

/// What a record says of the processes that are it.
pub(super) struct Claim {
    /// Its row; a record that is over has none.
    pub(super) row: Option<usize>,
    pub(super) pids: Vec<(u32, u64)>,
    pub(super) session: Option<String>,
}

impl Claim {
    /// Read process identities and keep the session join only for a listed record.
    pub(super) fn of(record: &Value, row: Option<usize>) -> Self {
        let pids = recorded_identities(record).collect();
        // A session that is over may be taken up again by hand.
        let session = row
            .and(
                record["session_id"]
                    .as_str()
                    .or_else(|| record["sessionId"].as_str()),
            )
            .map(str::to_owned);
        Self { row, pids, session }
    }
}

/// The PID and start-time pairs already used to attach records to processes.
fn recorded_identities(record: &Value) -> impl Iterator<Item = (u32, u64)> + '_ {
    [
        (&record["proc"], "pid", "start_time"),
        (record, "pid", "pid_start"),
        (record, "supervisor_pid", "supervisor_pid_start"),
        (&record["external_child"], "pid", "start"),
    ]
    .into_iter()
    .filter_map(|(at, pid, start)| {
        Some((u32::try_from(at[pid].as_u64()?).ok()?, at[start].as_u64()?))
    })
}

/// Claude's own PID and start time, recorded as a pair.
fn claude_identity(record: &Value) -> Option<(u32, u64)> {
    let pid = u32::try_from(record["pid"].as_u64()?)
        .ok()
        .filter(|pid| *pid > 0)?;
    let start = record["procStart"].as_str()?.parse().ok()?;
    Some((pid, start))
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

    /// Find the scanned worker by its exact identity, trying the job's roster entry first.
    pub(super) fn worker(
        &self,
        job: Option<&str>,
        record: &Value,
        running: &[Running],
    ) -> Option<usize> {
        let entry = self.0.as_ref().and_then(|workers| workers.get(job?));
        entry
            .into_iter()
            .chain([record])
            .filter_map(claude_identity)
            .chain(recorded_identities(record))
            .find_map(|identity| {
                running.iter().position(|process| {
                    process.program == "claude" && process.worker_identities().contains(&identity)
                })
            })
    }

    /// The fleet's one rule for a live background session (`row_is_live`), on a worker that
    /// records when its process started. Without that a living process id may belong to any
    /// process, so it leaves the life undecided.
    #[cfg(target_os = "linux")]
    fn life(&self, job: Option<&str>, session: Option<&str>) -> Life {
        let Some(workers) = &self.0 else {
            return Life::Unknown;
        };
        let row = serde_json::json!({"id": job, "sessionId": session, "state": "working"});
        let start_of = |pid: i64| {
            let pid = u32::try_from(pid).ok().filter(|pid| !exited(*pid))?;
            pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid)
                .map(|start| start.to_string())
        };
        let started = workers
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, worker)| {
                worker["procStart"]
                    .as_str()
                    .is_some_and(|start| !start.is_empty())
            });
        let started = Value::Object(started.map(|(id, w)| (id.clone(), w.clone())).collect());
        if pg_spawnd::session::row_is_live(&row, &started, &start_of) {
            Life::Alive
        } else if pg_spawnd::session::row_is_live(&row, workers, &start_of) {
            Life::Unknown
        } else {
            Life::Dead
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn life(&self, _: Option<&str>, _: Option<&str>) -> Life {
        Life::Unknown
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

/// Whether the run or session behind `record` is over (`Dead`, not listed), alive or undecided.
pub(super) fn life(source: Source, record: &Value, job: Option<&str>, roster: &Roster) -> Life {
    match source {
        // The process decides, not the state word: a session between two passes says `done`
        // and lives on. Where nothing proves a process, a job that says it is over is over.
        Source::ClaudeJob => match roster.life(job, record["sessionId"].as_str()) {
            Life::Unknown if ended(record) => Life::Dead,
            life => life,
        },
        _ if ended(record) => Life::Dead,
        Source::Run | Source::Lane => recorded(record),
        Source::Session => match record["session_id"].as_str() {
            Some(session) => roster.life(record["job_id"].as_str(), Some(session)),
            None => recorded(record),
        },
    }
}

/// What a record says of the processes that are it.
pub(super) struct Claim {
    /// Its row; a record that is over has none.
    pub(super) row: Option<usize>,
    pub(super) pids: Vec<(u32, u64)>,
    pub(super) session: Option<String>,
}
impl Claim {
    /// Name the identities the available process evidence can still bind to this record.
    pub(super) fn of(record: &Value, row: Option<usize>) -> Self {
        let pids = [
            (&record["proc"], "pid", "start_time"),
            (record, "pid", "pid_start"),
            (record, "supervisor_pid", "supervisor_pid_start"),
            (&record["external_child"], "pid", "start"),
        ]
        .into_iter()
        .filter_map(|(at, pid, start)| {
            Some((u32::try_from(at[pid].as_u64()?).ok()?, at[start].as_u64()?))
        })
        .collect();
        // A session that is over may be taken up again by hand.
        let session = row
            .and(
                record["session_id"]
                    .as_str()
                    .or_else(|| record["sessionId"].as_str()),
            )
            .map(str::to_owned);
        Self { row, pids, session }
    }
}
