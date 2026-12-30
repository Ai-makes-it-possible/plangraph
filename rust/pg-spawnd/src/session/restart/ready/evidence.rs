use super::Check;
use crate::record_file::open_record;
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
fn linked_transcripts(check: &Check<'_>, row: &Value, sid: &str) -> Option<Vec<PathBuf>> {
    let mut named = check.host.ready_jobs(row);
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
                named.extend(session["job_id"].as_str().map(str::to_owned));
            }
        }
    }
    named.extend(
        ["jobId", "id"]
            .into_iter()
            .filter_map(|key| row[key].as_str())
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    );
    named.push(sid[..8].to_owned());
    if named.iter().any(|id| id.contains(['/', '\\', '.'])) {
        return None;
    }
    let jobs = match fs::read_dir(check.config.join("jobs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut transcripts = Vec::new();
    for entry in jobs {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_file() {
            continue;
        }
        let Some(file) = optional_file(&entry.path().join("state.json"))? else {
            continue;
        };
        let state: serde_json::Map<String, Value> = serde_json::from_reader(file).ok()?;
        let matches = entry
            .file_name()
            .to_str()
            .is_some_and(|id| named.iter().any(|name| name == id));
        if !matches && state.get("sessionId").and_then(Value::as_str) != Some(sid) {
            continue;
        }
        if let Some(link) = state.get("linkScanPath") {
            let link = PathBuf::from(link.as_str()?);
            if !link.is_absolute() || link.extension().is_none_or(|ext| ext != "jsonl") {
                return None;
            }
            transcripts.push(link);
        }
    }
    Some(transcripts)
}

/// Check a fresh attendance lease, including the lease's publication time.
pub(super) fn unattended(dir: &Path, id: &str) -> Option<()> {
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

/// Require a quiet linked transcript or project copy and check every known copy.
pub(super) fn peer_idle(check: &Check<'_>, row: &Value, id: &str) -> Option<()> {
    if !crate::session::request::valid_id(id) {
        return None;
    }
    unattended(check.attendance, id)?;
    let transcript = format!("{id}.jsonl");
    let quiet_since = SystemTime::now().checked_sub(Duration::from_secs(1800))?;
    let quiet =
        |file: fs::File| (file.metadata().ok()?.modified().ok()? < quiet_since).then_some(());
    let mut found = false;
    for path in linked_transcripts(check, row, id)? {
        quiet(open_record(&path).ok()?)?;
        found = true;
    }
    match fs::read_dir(check.config.join("projects")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.ok()?;
                if entry.file_type().ok()?.is_file() {
                    continue;
                }
                if let Some(file) = optional_file(&entry.path().join(&transcript))? {
                    quiet(file)?;
                    found = true;
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    found.then_some(())
}
