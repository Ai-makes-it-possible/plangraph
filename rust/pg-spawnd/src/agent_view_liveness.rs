//! Whether the process or unit behind an inventory record is alive now.
use pg_worker_core::{run::record::is_terminal_status, session_live::record_life};
use serde_json::Value;
use std::{fs, io, path::Path};

pub(super) use pg_worker_core::session_live::Life;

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

    /// The fleet's one rule for a live background session (`row_is_live`).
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

pub(super) fn life(source: Source, record: &Value, job: Option<&str>, roster: &Roster) -> Life {
    match source {
        Source::Run | Source::Lane => record_life(record, &exited),
        Source::Session => match record["session_id"].as_str() {
            Some(session) => roster.life(record["job_id"].as_str(), Some(session)),
            None => record_life(record, &exited),
        },
        Source::ClaudeJob => match record["state"].as_str() {
            Some("working" | "blocked") => roster.life(job, record["sessionId"].as_str()),
            _ => Life::Unknown,
        },
    }
}
