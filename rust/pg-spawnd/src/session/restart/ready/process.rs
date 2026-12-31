use super::{Machine, ReadyProcess};
use serde_json::Value;
use std::{fs, io, io::ErrorKind, path::Path};

// The same strict daemon evidence applies to a background worker and to an interactive peer's
// associated job. A missing roster is usable only when the watchdog can establish daemon absence.
fn workers(machine: &Machine) -> io::Result<Value> {
    #[cfg(target_os = "linux")]
    {
        use crate::session::restart::context_watch::daemon::{judge, Daemon};
        let proc_root =
            crate::session::paths::var("PLANGRAPH_PROC_ROOT").unwrap_or_else(|| "/proc".into());
        match judge(&machine.daemon_roster(), Path::new(&proc_root)) {
            Daemon::Workers(workers) => Ok(workers),
            Daemon::Gone => Ok(Value::Null),
            Daemon::Silent(reason) | Daemon::Broken(reason) => Err(io::Error::other(reason)),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = machine;
        Err(io::Error::other("cannot verify local Claude daemon"))
    }
}

pub(in crate::session::restart) fn ready_process(
    machine: &Machine,
    row: &Value,
) -> io::Result<Option<ReadyProcess>> {
    use crate::session::restart::lifecycle::{session_rows, worker_for};
    if !session_rows(std::slice::from_ref(row)) {
        return Err(io::Error::other(
            "agents roster row lacks identity or liveness",
        ));
    }
    let interactive = row["status"]
        .as_str()
        .is_some_and(|status| !status.is_empty());
    if row["state"] == "done"
        || (!interactive && !matches!(row["state"].as_str(), Some("working" | "blocked")))
    {
        return Ok(None);
    }
    let workers = workers(machine)?;
    let Some(process) = worker_for(row, &workers).or(interactive.then_some(row)) else {
        return Ok(None);
    };
    let pid = process["pid"]
        .as_i64()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| io::Error::other("missing process id"))?;
    match read_process_start(pid) {
        Ok(found) => Ok(process["procStart"]
            .as_str()
            .is_none_or(|start| start.is_empty() || start == found)
            .then_some(ReadyProcess::Verified { pid, start: found })),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl ReadyProcess {
    pub(in crate::session::restart) fn still_running(&self) -> io::Result<bool> {
        match self {
            Self::Verified { pid, start } => match read_process_start(*pid) {
                Ok(found) => Ok(found == *start),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
                Err(error) => Err(error),
            },
            Self::Unverified => Err(io::Error::other("missing process identity")),
        }
    }
}

/// Field 22 of the process stat file, with read failures distinct from a missing process.
pub(in crate::session::restart) fn read_process_start(pid: i64) -> io::Result<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    stat.rsplit_once(')')
        .and_then(|(_, after_name)| after_name.split_whitespace().nth(19))
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("malformed process stat"))
}

pub(in crate::session::restart) fn ready_jobs(
    machine: &Machine,
    row: &Value,
) -> io::Result<Vec<String>> {
    Ok(workers(machine)?
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, worker)| worker["sessionId"] == row["sessionId"])
        .map(|(id, worker)| worker["jobId"].as_str().unwrap_or(id).to_owned())
        .collect())
}
