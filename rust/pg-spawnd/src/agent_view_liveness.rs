//! Whether the process or unit behind an inventory record is alive now.
use pg_worker_core::{
    run::record::is_terminal_status,
    slots::{GroupLiveness, GroupState, ProcessState},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

/// Of the records of one session a live one counts before one that proves nothing, by this
/// order of declaration. `Dead` records are unlisted unless an exact scan match recovers a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Life {
    Alive,
    Dead,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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

impl Found {
    /// The session field in this source's record format.
    pub(super) fn session(&self) -> Option<&str> {
        let key = if self.kind == Source::ClaudeJob {
            "sessionId"
        } else {
            "session_id"
        };
        self.record[key].as_str()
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

/// Every complete identity that can name a scanned worker.
pub(super) fn identities(record: &Value) -> impl Iterator<Item = (u32, u64)> + '_ {
    claude_identity(record)
        .into_iter()
        .chain(recorded_identities(record))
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
pub(super) struct Roster {
    workers: Option<Value>,
    observed: HashMap<(u32, u64), ProcessState>,
}

enum RosterEntry<'a> {
    Keyed(&'a Value),
    Session(&'a Value),
    Ambiguous,
    Missing,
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
    /// Read the roster and probe each exact identity once, after the process scan.
    pub(super) fn read(home: &Path) -> (Self, Option<io::Error>) {
        let (workers, error) = match workers(&home.join(".claude/daemon/roster.json")) {
            Ok(workers) => (Some(workers), None),
            Err(error) => {
                let broken = error.kind() != io::ErrorKind::NotFound;
                (None, broken.then_some(error))
            }
        };
        let observed = Self::probe(workers.as_ref());
        (Self { workers, observed }, error)
    }

    /// Observe exactly the roster identities that can overrule a scan.
    fn probe(workers: Option<&Value>) -> HashMap<(u32, u64), ProcessState> {
        #[cfg(not(target_os = "linux"))]
        {
            let _ = workers;
            HashMap::new()
        }
        #[cfg(target_os = "linux")]
        {
            let mut observed = HashMap::new();
            if let Some(workers) = workers.and_then(Value::as_object) {
                let probe = pg_worker_core::slots::LinuxLiveness::host();
                for (pid, start) in workers.values().filter_map(claude_identity) {
                    observed.entry((pid, start)).or_insert_with(|| {
                        let state = probe.process_state(pid, start);
                        if state != ProcessState::Dead
                            && pg_spawnd::unix_process::pid_gone(pid, Some(start))
                        {
                            ProcessState::Dead
                        } else {
                            state
                        }
                    });
                }
            }
            observed
        }
    }

    /// A keyed worker is authoritative. An ambiguous session still has records, but
    /// cannot attest the identity of any one worker.
    fn entry(&self, job: Option<&str>, session: Option<&str>) -> RosterEntry<'_> {
        let Some(workers) = self.workers.as_ref().and_then(Value::as_object) else {
            return RosterEntry::Missing;
        };
        if let Some(entry) = job.and_then(|id| workers.get(id)) {
            return RosterEntry::Keyed(entry);
        }
        let Some(session) = session else {
            return RosterEntry::Missing;
        };
        let mut found = workers.values().filter(|w| w["sessionId"] == session);
        match (found.next(), found.next()) {
            (Some(_), Some(_)) => RosterEntry::Ambiguous,
            (Some(entry), None) => RosterEntry::Session(entry),
            _ => RosterEntry::Missing,
        }
    }

    /// The roster's complete worker identity and whether it names the job directly.
    pub(super) fn identity(
        &self,
        job: Option<&str>,
        session: Option<&str>,
    ) -> Option<((u32, u64), bool)> {
        match self.entry(job, session) {
            RosterEntry::Keyed(entry) => Some((claude_identity(entry)?, true)),
            RosterEntry::Session(entry) => Some((claude_identity(entry)?, false)),
            RosterEntry::Missing | RosterEntry::Ambiguous => None,
        }
    }

    /// True only for evidence that the exact roster worker has ended.
    pub(super) fn confirmed_dead(&self, id: (u32, u64)) -> bool {
        self.observed.get(&id) == Some(&ProcessState::Dead)
    }

    /// A missing entry still means the daemon does not list the record. Only a probe of
    /// an exact identity can contradict a scanned worker.
    #[cfg(target_os = "linux")]
    fn life(&self, job: Option<&str>, session: Option<&str>) -> Life {
        let entry = match self.entry(job, session) {
            RosterEntry::Keyed(entry) | RosterEntry::Session(entry) => entry,
            RosterEntry::Missing if self.workers.is_some() => return Life::Dead,
            RosterEntry::Missing | RosterEntry::Ambiguous => return Life::Unknown,
        };
        if let Some(state) = claude_identity(entry).and_then(|id| self.observed.get(&id)) {
            return match state {
                ProcessState::Alive => Life::Alive,
                ProcessState::Dead => Life::Dead,
                ProcessState::Unknown => Life::Unknown,
            };
        }
        let pid = entry["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok());
        match pid {
            Some(pid) if pid > 0 && !exited(pid) => Life::Unknown,
            _ => Life::Dead,
        }
    }

    /// The Unix roster provides no host liveness probe on this platform.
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
