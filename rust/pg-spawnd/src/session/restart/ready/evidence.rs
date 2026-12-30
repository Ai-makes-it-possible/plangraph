use super::{in_role, session_id, Check, Guard, Machine, PeerProof};
use crate::record_file::open_record;
use crate::session::restart::lifecycle::ReadyProcess;
use serde_json::Value;
use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Read a launch owner by ID, with the saved name as the fallback for legacy records.
#[derive(Default)]
pub(super) struct Owner {
    id: Option<String>,
    name: Option<String>,
}

impl Owner {
    pub(super) fn read(path: &Path) -> Result<Self, String> {
        let unreadable = || format!("unreadable launch record {}", path.display());
        let Some(file) = optional_file(path).ok_or_else(unreadable)? else {
            return Ok(Self::default());
        };
        let spec: serde_json::Map<String, Value> =
            serde_json::from_reader(file).map_err(|_| unreadable())?;
        let field = |key| {
            spec.get(key)
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Ok(Self {
            id: field("session_id"),
            name: field("session_name"),
        })
    }

    pub(super) fn matches(&self, row: &Value) -> bool {
        if let Some(id) = &self.id {
            return row["sessionId"] == id.as_str();
        }
        self.name.as_ref().is_some_and(|saved| {
            row["name"].as_str().is_some_and(|name| {
                name == saved
                    || name.strip_prefix(saved).is_some_and(|suffix| {
                        suffix.chars().next().is_some_and(char::is_whitespace)
                    })
            })
        })
    }
}

/// Distinguish an absent file from unreadable or non-regular evidence.
fn optional_file(path: &Path) -> Option<Option<fs::File>> {
    match open_record(path) {
        Ok(file) => Some(Some(file)),
        Err(err) if err.kind() == ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

/// Read every job transcript identified by the roster, daemon or job state.
fn linked_transcripts(check: &Check<'_>, row: &Value, sid: &str) -> Option<Vec<PathBuf>> {
    let mut required = check.host.ready_jobs(row).ok()?;
    if let Some(name) = row["name"]
        .as_str()
        .filter(|name| crate::session::paths::basename(name))
    {
        let record = check
            .state
            .join("launch/sessions")
            .join(format!("{name}.json"));
        if let Some(file) = optional_file(&record)? {
            let session: Value = serde_json::from_reader(file).ok()?;
            if session["session_id"] == sid {
                required.extend(
                    session["job_id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned),
                );
            }
        }
    }
    required.extend(
        row["jobId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    );
    let mut named = required.clone();
    named.extend(
        row["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    );
    named.push(sid[..8].to_owned());
    if named.iter().any(|id| id.contains(['/', '\\', '.'])) {
        return None;
    }
    let jobs = match fs::read_dir(check.config.join("jobs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound && required.is_empty() => {
            return Some(Vec::new())
        }
        Err(_) => return None,
    };
    let mut transcripts = Vec::new();
    for entry in jobs {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_file() {
            continue;
        }
        let basename = entry.file_name();
        let matches = basename
            .to_str()
            .is_some_and(|id| named.iter().any(|name| name == id));
        let state = match optional_file(&entry.path().join("state.json")) {
            Some(Some(file)) => {
                serde_json::from_reader::<_, serde_json::Map<String, Value>>(file).ok()
            }
            Some(None) if !matches => continue,
            Some(None) => return None,
            None => None,
        };
        let Some(state) = state else {
            if matches {
                return None;
            }
            continue;
        };
        let reported = state.get("sessionId").and_then(Value::as_str);
        if matches && reported.is_some_and(|session| session != sid) {
            return None;
        }
        if !matches && reported != Some(sid) {
            continue;
        }
        required.retain(|name| basename.to_str() != Some(name.as_str()));
        if let Some(link) = state.get("linkScanPath") {
            let link = PathBuf::from(link.as_str()?);
            if !link.is_absolute() || link.extension().is_none_or(|ext| ext != "jsonl") {
                return None;
            }
            transcripts.push(link);
        }
    }
    required.is_empty().then_some(transcripts)
}

/// Check a fresh attendance lease, including the lease's publication time.
fn unattended(dir: &Path, id: &str) -> Option<()> {
    if let Some(file) = optional_file(&dir.join(format!("{id}.attended.json")))? {
        let issued = file
            .metadata()
            .ok()?
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs_f64();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs_f64();
        let until = serde_json::from_reader::<_, Value>(file).ok()?["until"].as_f64()?;
        if until > now || !(issued..=issued + 3600.0).contains(&until) {
            return None;
        }
    }
    Some(())
}

/// A closing roster read catches work that resumed while transcript files were inspected.
pub(super) fn recheck_rows(
    check: &Check<'_>,
    guard: &Guard,
    proof: &PeerProof,
    sampled: &[Value],
    latest: &[Value],
    earlier: impl IntoIterator<Item = QuietPeer>,
) -> Result<Vec<QuietPeer>, String> {
    let owners = check.owners()?;
    let keys = [
        "name",
        "status",
        "state",
        "jobId",
        "id",
        "pid",
        "procStart",
        "startedAt",
        "host",
    ];
    let mut activity = Vec::new();
    for peer in earlier {
        if !latest.iter().any(|row| session_id(row) == peer.id) {
            let error = || {
                format!(
                    "live session {} of {} disappeared during admission",
                    peer.id, check.role
                )
            };
            if peer.process.still_running().map_err(|_| error())? {
                return Err(error());
            }
        }
    }
    for row in latest {
        let id = session_id(row);
        let recorded = owners.records.iter().any(|owner| owner.matches(row));
        if id == guard.sid
            || !(recorded
                || guard.admitted.iter().any(|peer| peer == id)
                || in_role(row, check.role, owners.selected.as_deref()))
        {
            continue;
        }
        let unchanged = sampled
            .iter()
            .any(|old| session_id(old) == id && keys.iter().all(|key| old[*key] == row[*key]));
        let Some(process) = check.live(row)? else {
            continue;
        };
        if !recorded && unchanged && proof.idle.iter().any(|peer| peer == id) {
            activity.push(peer_idle(check, row, id, process).ok_or_else(|| {
                format!(
                    "live session {id} of {} changed during admission",
                    check.role
                )
            })?);
        } else {
            return Err(format!(
                "live session {id} of {} changed during admission",
                check.role
            ));
        }
    }
    Ok(activity)
}

/// Keep the paths of the transcript copies so a later pass can check their current activity.
pub(super) struct QuietPeer {
    pub(super) id: String,
    transcripts: Vec<PathBuf>,
    pub(super) process: ReadyProcess,
}

impl QuietPeer {
    pub(super) fn still_quiet(&self, attendance: &Path) -> bool {
        self.transcripts
            .iter()
            .all(|path| open_record(path).ok().and_then(quiet).is_some())
            && unattended(attendance, &self.id).is_some()
    }
}

fn quiet(file: fs::File) -> Option<()> {
    let quiet_since = SystemTime::now().checked_sub(Duration::from_secs(1800))?;
    (file.metadata().ok()?.modified().ok()? < quiet_since).then_some(())
}

/// Require a quiet linked transcript or project copy and check every known copy.
pub(super) fn peer_idle(
    check: &Check<'_>,
    row: &Value,
    id: &str,
    process: ReadyProcess,
) -> Option<QuietPeer> {
    if !crate::session::request::valid_id(id) {
        return None;
    }
    unattended(check.attendance, id)?;
    let transcript = format!("{id}.jsonl");
    let mut transcripts = linked_transcripts(check, row, id)?;
    for path in &transcripts {
        quiet(open_record(path).ok()?)?;
    }
    match fs::read_dir(check.config.join("projects")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.ok()?;
                if entry.file_type().ok()?.is_file() {
                    continue;
                }
                let path = entry.path().join(&transcript);
                if let Some(file) = optional_file(&path)? {
                    quiet(file)?;
                    transcripts.push(path);
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    (!transcripts.is_empty()).then(|| QuietPeer {
        id: id.to_owned(),
        transcripts,
        process,
    })
}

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
    fn still_running(&self) -> io::Result<bool> {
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
