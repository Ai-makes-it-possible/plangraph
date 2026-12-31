pub(in crate::session::restart) use super::process::{
    read_process_start, ready_jobs, ready_process,
};
use super::{in_role, session_id, witness::Witness, Check, Guard, PeerProof};
use crate::record_file::open_record;
use crate::session::restart::lifecycle::ReadyProcess;
use serde_json::Value;
use std::{
    fs,
    io::ErrorKind,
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
fn linked_transcripts(
    check: &Check<'_>,
    row: &Value,
    sid: &str,
    jobs: &[String],
    witness: &mut Witness,
) -> Option<Vec<PathBuf>> {
    let mut required = jobs.to_vec();
    let numbered = super::super::lifecycle::counter_of(row, check.role)
        .map(|seq| format!("{}-{seq:04}", check.role));
    if let Some(name) = numbered
        .as_deref()
        .or_else(|| row["name"].as_str())
        .filter(|name| crate::session::paths::basename(name))
    {
        let record = check
            .state
            .join("launch/sessions")
            .join(format!("{name}.json"));
        witness.watch(&record)?;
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
    let directory = check.config.join("jobs");
    witness.watch(&directory)?;
    let jobs = match fs::read_dir(directory) {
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
        let path = entry.path().join("state.json");
        // Existing jobs can acquire a session link without changing the jobs directory.
        witness.watch_entry(&path)?;
        let state = match optional_file(&path) {
            Some(Some(file)) => file
                .metadata()
                .ok()
                .zip(serde_json::from_reader::<_, serde_json::Map<String, Value>>(file).ok()),
            Some(None) if !matches => continue,
            Some(None) => return None,
            None => None,
        };
        let Some((before, state)) = state else {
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
        witness.watch_open(path, before);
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
    guard.check_missing(check.role, latest)?;
    for row in latest {
        let id = session_id(row);
        let recorded = owners.records.iter().any(|owner| owner.matches(row));
        if id == guard.sid
            || !(recorded
                || guard.peers.contains_key(id)
                || in_role(row, check.role, owners.selected.as_deref()))
        {
            continue;
        }
        let unchanged = sampled
            .iter()
            .any(|old| session_id(old) == id && keys.iter().all(|key| old[*key] == row[*key]));
        let Some(process) = guard.check_process(check, row)? else {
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

/// Keep the original copies and the identities needed to rediscover evidence at launch.
pub(super) struct QuietPeer {
    pub(super) id: String,
    row: Value,
    jobs: Vec<String>,
    transcripts: Vec<PathBuf>,
    witness: Witness,
    pub(super) process: ReadyProcess,
}

impl QuietPeer {
    fn still_quiet(&self) -> bool {
        self.transcripts
            .iter()
            .all(|path| open_record(path).ok().and_then(quiet).is_some())
    }
}

/// Rediscover every peer's evidence, then check that nothing changed during discovery.
pub(super) fn revalidate(check: &Check<'_>, activity: &[QuietPeer]) -> Result<(), String> {
    let changed = |id: &str| {
        format!(
            "live session {id} of {} changed during admission",
            check.role
        )
    };
    let mut refreshed = Vec::with_capacity(activity.len());
    for peer in activity {
        if check.live(&peer.row)?.as_ref() != Some(&peer.process) {
            return Err(changed(&peer.id));
        }
        refreshed.push(
            peer_idle(check, &peer.row, &peer.id, peer.process.clone())
                .ok_or_else(|| changed(&peer.id))?,
        );
    }
    for (old, current) in activity.iter().zip(&refreshed) {
        let mut jobs = check
            .host
            .ready_jobs(&current.row)
            .map_err(|error| format!("{}: {error}", changed(&current.id)))?;
        jobs.sort_unstable();
        if jobs != current.jobs || check.live(&current.row)?.as_ref() != Some(&current.process) {
            return Err(changed(&old.id));
        }
    }
    for (old, current) in activity.iter().zip(&refreshed) {
        if !old.still_quiet() || !current.still_quiet() || !current.witness.unchanged() {
            return Err(changed(&old.id));
        }
    }
    for peer in activity {
        unattended(check.attendance, &peer.id).ok_or_else(|| changed(&peer.id))?;
    }
    Ok(())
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
    let mut jobs = check.host.ready_jobs(row).ok()?;
    jobs.sort_unstable();
    let mut witness = Witness::default();
    let mut transcripts = linked_transcripts(check, row, id, &jobs, &mut witness)?;
    for path in &transcripts {
        quiet(open_record(path).ok()?)?;
    }
    let projects = check.config.join("projects");
    witness.watch(&projects)?;
    match fs::read_dir(projects) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.ok()?;
                if entry.file_type().ok()?.is_file() {
                    continue;
                }
                let project = entry.path();
                witness.watch(&project)?;
                let path = project.join(&transcript);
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
        row: row.clone(),
        jobs,
        transcripts,
        witness,
        process,
    })
}
