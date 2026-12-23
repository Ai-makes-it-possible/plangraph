//! Whether the process behind a session row or a run record is alive: the one rule that the
//! restart lifecycle, the agent inventory and the handoff checker share.

use crate::slots::{GroupLiveness, GroupState, ProcessState};
use serde_json::Value;

/// One definition of "this `claude agents --json` row is a live session" (the fleet's
/// `fleet_hosts.is_live_row`): an interactive row carries `status` and needs a live process;
/// a background row carries `state` only, and the daemon keeps its record after the worker
/// died, so it is live only when the daemon roster has a running worker for it. `workers` is
/// the daemon roster's worker map; `start_of` reads the start time of a process id.
pub fn row_is_live(row: &Value, workers: &Value, start_of: &dyn Fn(i64) -> Option<String>) -> bool {
    if row["status"].as_str().is_some_and(|s| !s.is_empty()) {
        return row["state"] != "done" && worker_is_live(row, workers, start_of);
    }
    if !matches!(row["state"].as_str(), Some("working" | "blocked")) {
        return false;
    }
    worker_is_live(row, workers, start_of)
}

/// Verify a session's process identity against the daemon roster or its interactive row.
pub fn worker_is_live(
    row: &Value,
    workers: &Value,
    start_of: &dyn Fn(i64) -> Option<String>,
) -> bool {
    let by_id = row["id"].as_str().and_then(|id| workers.get(id));
    let worker = by_id.or_else(|| {
        let sid = row["sessionId"].as_str()?;
        workers
            .as_object()?
            .values()
            .find(|w| w["sessionId"] == sid)
    });
    let process = match worker {
        Some(worker) => worker,
        None if row["status"]
            .as_str()
            .is_some_and(|status| !status.is_empty()) =>
        {
            row
        }
        None => return false,
    };
    let Some(pid) = process["pid"].as_i64().filter(|pid| *pid > 0) else {
        return false;
    };
    match (start_of(pid), process["procStart"].as_str()) {
        (None, _) => false,
        (Some(_), None | Some("")) => true,
        (Some(found), Some(recorded)) => found == recorded,
    }
}

/// Field 22 of a `/proc/<pid>/stat` line, the process start time the daemon roster records.
pub fn start_time_of(stat: &str) -> Option<String> {
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_whitespace().nth(19).map(str::to_owned)
}

/// What the recorded identities of a run prove about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Life {
    Alive,
    Dead,
    Unknown,
}

/// The process probe of this platform, when it has one.
fn host_probe() -> Option<Box<dyn GroupLiveness>> {
    #[cfg(target_os = "linux")]
    return Some(Box::new(crate::slots::LinuxLiveness::host()));
    #[cfg(windows)]
    return Some(Box::new(crate::slots::JobLiveness));
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

/// Any live identity or group member of a run record proves life; death needs every probe to
/// prove it. Only for records whose processes run on this computer. `exited` says whether a
/// process is over although its parent has not reaped it.
pub fn record_life(record: &Value, exited: &dyn Fn(u32) -> bool) -> Life {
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
