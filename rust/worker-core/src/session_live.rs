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

/// Whether a `/proc/<pid>/stat` line is of a process that has exited and only waits to be
/// reaped.
pub fn exited_stat(stat: &str) -> bool {
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .is_some_and(|state| matches!(state, "Z" | "X"))
}

/// Prove that a positive PID exited (a zombie has) or, on Linux, belongs to another process.
#[cfg(unix)]
pub fn pid_gone(pid: u32, expected_start: Option<u64>) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => {
            return crate::run::group_unix::parse_stat(&stat).is_some_and(|(state, _, start)| {
                matches!(state, 'Z' | 'X') || expected_start.is_some_and(|want| start != want)
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return false,
    }
    #[cfg(not(target_os = "linux"))]
    let _ = expected_start;
    // SAFETY: signal zero only probes existence of this positive PID.
    (unsafe { libc::kill(pid, 0) } == -1)
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// A process that has exited is over even while nobody has reaped it.
pub fn exited(pid: u32) -> bool {
    #[cfg(unix)]
    return pid_gone(pid, None);
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// A role's launch record, or its `.pending.json` twin when that is the later launch: ordered
/// by the record's own `seq`, then `ts` (the pending one wins a tie); by file time only when
/// either record carries neither. A start that no one promoted yet is still the newest launch.
pub fn newest_launch_record(
    record: &std::path::Path,
    load: &dyn Fn(&std::path::Path) -> Option<Value>,
) -> Option<Value> {
    let pending_path = record.with_extension("pending.json");
    let pending = load(&pending_path).filter(Value::is_object);
    let saved = load(record);
    let (Some(pending), Some(saved)) = (pending.clone(), saved.clone()) else {
        return pending.or(saved);
    };
    let order = |doc: &Value| Some((doc["seq"].as_u64()?, doc["ts"].as_u64().unwrap_or(0)));
    let pending_wins = match (order(&pending), order(&saved)) {
        (Some(p), Some(r)) => p >= r,
        _ => {
            let modified =
                |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            modified(&pending_path) > modified(record)
        }
    };
    Some(if pending_wins { pending } else { saved })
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
    let group = record["proc"]["group"]
        .as_str()
        .map(|group| match probe.group_state(group) {
            GroupState::Live(_) => Life::Alive,
            GroupState::Empty | GroupState::Gone => Life::Dead,
            GroupState::Unknown => Life::Unknown,
        });
    identities_life(
        record,
        group,
        exited,
        &|pid, start| match probe.process_state(pid, start) {
            ProcessState::Alive => Life::Alive,
            ProcessState::Dead => Life::Dead,
            ProcessState::Unknown => Life::Unknown,
        },
    )
}

/// `record_life` with what was observed of the group and of each process, so a record of
/// another computer is judged by the same identities.
pub fn identities_life(
    record: &Value,
    group: Option<Life>,
    exited: &dyn Fn(u32) -> bool,
    process: &dyn Fn(u32, u64) -> Life,
) -> Life {
    let (mut dead, mut unknown) = (false, false);
    match group {
        Some(Life::Alive) => return Life::Alive,
        Some(Life::Dead) => dead = true,
        Some(Life::Unknown) => unknown = true,
        None => {}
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
            Some(start) => process(pid, start),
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
