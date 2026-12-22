//! Whether the process or unit behind an inventory record is alive now.
use pg_worker_core::{
    run::record::is_terminal_status,
    slots::{GroupLiveness, GroupState, ProcessState},
};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

impl Roster {
    pub(super) fn read(home: &Path) -> Self {
        let workers = std::fs::read(home.join(".claude/daemon/roster.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map(|mut roster| roster["workers"].take())
            .filter(Value::is_object);
        Self(workers)
    }

    /// The fleet's one rule for a live background session (`row_is_live`).
    #[cfg(target_os = "linux")]
    fn life(&self, job: Option<&str>, session: Option<&str>) -> Life {
        let Some(workers) = &self.0 else {
            return Life::Unknown;
        };
        let row = serde_json::json!({"id": job, "sessionId": session, "state": "working"});
        let start_of = |pid: i64| {
            let pid = u32::try_from(pid).ok()?;
            pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid)
                .map(|start| start.to_string())
        };
        if pg_spawnd::session::row_is_live(&row, workers, &start_of) {
            Life::Alive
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

/// A process recorded without its start time is only ever proven gone, never alive.
fn unidentified(pid: u32) -> Life {
    #[cfg(unix)]
    if pg_spawnd::unix_process::pid_gone(pid, None) {
        return Life::Dead;
    }
    #[cfg(not(unix))]
    let _ = pid;
    Life::Unknown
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
            Some(start) => match probe.process_state(pid, start) {
                ProcessState::Alive => Life::Alive,
                ProcessState::Dead => Life::Dead,
                ProcessState::Unknown => Life::Unknown,
            },
            None => unidentified(pid),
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

pub(super) fn life(source: Source, record: &Value, job: Option<&str>, roster: &Roster) -> Life {
    match source {
        Source::Run | Source::Lane => recorded(record),
        Source::Session => match record["session_id"].as_str() {
            Some(session) => roster.life(record["job_id"].as_str(), Some(session)),
            None => recorded(record),
        },
        Source::ClaudeJob => match record["state"].as_str() {
            Some("working" | "blocked") => roster.life(job, record["sessionId"].as_str()),
            _ => Life::Unknown,
        },
    }
}
