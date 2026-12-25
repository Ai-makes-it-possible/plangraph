//! The worklog of Done lines: one JSON object per line, each finished step once.

use super::Card;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

type Identity = (String, String, String, String);

fn path() -> Result<PathBuf, String> {
    let set = |key: &str| std::env::var_os(key).filter(|value| !value.is_empty());
    if let Some(path) = set("FLEET_WORKLOG") {
        return Ok(path.into());
    }
    let state = set("XDG_STATE_HOME").map(PathBuf::from).or_else(|| {
        set("HOME")
            .or_else(|| set("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(".local/state"))
    });
    state
        .map(|state| state.join("fleet/worklog.jsonl"))
        .ok_or_else(|| "no HOME for the worklog".into())
}

/// The same step whatever card or session names it: UTC month, day and time, item, ref, evidence.
fn identity(stamp: &str, item: &str, reference: &str, evidence: &str) -> Identity {
    let reference = if reference.is_empty() { "-" } else { reference };
    (
        stamp.to_owned(),
        item.to_owned(),
        reference.to_owned(),
        evidence.split_whitespace().collect::<Vec<_>>().join(" "),
    )
}

/// `MM-DDTHH:MM` of a stored time: a UTC text with or without its year, or epoch seconds.
fn month_day_time(ts: &Value) -> Option<String> {
    if let Some(seconds) = ts.as_f64() {
        let time = chrono::DateTime::from_timestamp(seconds as i64, 0)?;
        return Some(time.format("%m-%dT%H:%M").to_string());
    }
    let text = ts.as_str()?;
    let at = text.find('T')?;
    Some(text.get(at.checked_sub(5)?..at + 6)?.to_owned())
}

/// The identities the stored lines hold; a line that cannot be read refuses the whole file.
fn stored(text: &str) -> Result<HashSet<Identity>, String> {
    let mut seen = HashSet::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: Option<Value> = serde_json::from_str(line).ok();
        let found = row.as_ref().and_then(|row| {
            Some(identity(
                &month_day_time(&row["ts"])?,
                row["item"].as_str()?,
                row["ref"].as_str().unwrap_or("-"),
                row["evidence"].as_str()?,
            ))
        });
        let Some(found) = found else {
            return Err(format!("line {} of the worklog is unreadable", index + 1));
        };
        seen.insert(found);
    }
    Ok(seen)
}

/// Append the card's Done lines that are not stored yet, under an exclusive lock.
pub(super) fn append(card: &Card, source: &Path) -> Result<usize, String> {
    let path = path()?;
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(failed)?;
    file.lock().map_err(failed)?;
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(failed)?;
    let mut seen = stored(&text)?;
    let mut rows = String::new();
    let mut added = 0;
    if !text.is_empty() && !text.ends_with('\n') {
        rows.push('\n');
    }
    for done in &card.done {
        let stamp = done.time.format("%m-%dT%H:%M").to_string();
        if !seen.insert(identity(
            &stamp,
            &done.item,
            &done.reference,
            &done.evidence,
        )) {
            continue;
        }
        let row = json!({
            "ts": done.time.format("%Y-%m-%dT%H:%MZ").to_string(),
            "role": card.role, "session": card.session, "item": done.item,
            "ref": done.reference, "evidence": done.evidence,
            "src": source.to_string_lossy(),
        });
        rows.push_str(&format!("{row}\n"));
        added += 1;
    }
    if added > 0 {
        file.write_all(rows.as_bytes()).map_err(failed)?;
        file.sync_data().map_err(failed)?;
    }
    Ok(added)
}
