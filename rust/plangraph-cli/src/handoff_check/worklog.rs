//! `--log`: the card's Done lines go to the fleet worklog, each once. The identity of a line
//! is its month, day and time, its id, its ref and its evidence; the card file and the session
//! that reported it are not part of it.

use super::card::{Done, Header};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read, Write},
    path::Path,
};

/// The identity of a Done line, the same for a card line and its stored record.
fn identity(stamp: &str, item: &str, reference: Option<&str>, evidence: &str) -> String {
    let evidence: Vec<&str> = evidence.split_whitespace().collect();
    format!(
        "{stamp} {item} {} {}",
        reference.unwrap_or("-"),
        evidence.join(" ")
    )
}

fn stored_identity(line: &str) -> Option<String> {
    let row: Value = serde_json::from_str(line).ok()?;
    Some(identity(
        row["ts"].as_str()?.get(5..)?,
        row["item"].as_str()?,
        row["ref"].as_str(),
        row["evidence"].as_str()?,
    ))
}

/// Append the lines the worklog does not hold yet, under its lock; returns how many.
pub(super) fn append(
    worklog: &Path,
    header: &Header,
    done: &[Done],
    source: &Path,
) -> io::Result<usize> {
    if done.is_empty() {
        return Ok(0);
    }
    if let Some(parent) = worklog.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(worklog)?;
    file.lock()?;
    let mut old = Vec::new();
    file.read_to_end(&mut old)?;
    let old = String::from_utf8_lossy(&old);
    let mut seen: HashSet<String> = old.lines().filter_map(stored_identity).collect();
    let mut new = String::new();
    let mut count = 0;
    for entry in done {
        let ts = entry.ts.format("%Y-%m-%dT%H:%MZ").to_string();
        let key = identity(
            &ts[5..],
            &entry.item,
            entry.reference.as_deref(),
            &entry.evidence,
        );
        if seen.insert(key) {
            let row = json!({"ts": ts, "role": header.role, "session": header.session,
                "item": entry.item, "ref": entry.reference, "evidence": entry.evidence,
                "src": source.display().to_string()});
            new.push_str(&format!("{row}\n"));
            count += 1;
        }
    }
    if count > 0 {
        // A writer that was killed mid-line must not swallow the first new record.
        if !old.is_empty() && !old.ends_with('\n') {
            new.insert(0, '\n');
        }
        file.write_all(new.as_bytes())?;
        file.sync_data()?;
    }
    Ok(count)
}
