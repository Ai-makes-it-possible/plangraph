//! The `Late notes` lines of `resume-digest`: what the predecessor changed in its handoff
//! or card after `ready`, read from `<handoff stem>.late-notes.md` next to the handoff of
//! the role's newest launch record.

use crate::handoff_check::scrub;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// The most late-note lines the page shows.
const SHOWN: usize = 40;
const READ_MAX: u64 = 1 << 16;

/// The handoff of the newest of the role's record and its pending record.
fn handoff_of(routing: &Path, home: &Path, role: &str) -> Option<PathBuf> {
    [format!("{role}.json"), format!("{role}.pending.json")]
        .iter()
        .filter_map(|name| {
            let path = routing.join("launch").join(name);
            let written = fs::metadata(&path).ok()?.modified().ok()?;
            let record: Value = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
            let handoff = record["handoff"].as_str().filter(|h| !h.is_empty())?;
            let handoff = match handoff.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => Path::new(record["cwd"].as_str().unwrap_or(".")).join(handoff),
            };
            Some((written, handoff))
        })
        .max_by_key(|(written, _)| *written)
        .map(|(_, handoff)| handoff)
}

/// The page lines; empty when there is no late note for the current ready snapshot.
pub fn section(routing: &Path, home: &Path, role: &str) -> Vec<String> {
    let Some(handoff) = handoff_of(routing, home, role) else {
        return Vec::new();
    };
    let stem = handoff.file_stem().unwrap_or_default().to_string_lossy();
    let stem = stem.strip_suffix(".ready-snapshot").unwrap_or(&stem);
    let sidecar = handoff.with_file_name(format!("{stem}.late-notes.md"));
    let mut bytes = Vec::new();
    let read = fs::metadata(&sidecar)
        .is_ok_and(|found| found.is_file())
        .then(|| fs::File::open(&sidecar))
        .and_then(Result::ok)
        .is_some_and(|file| file.take(READ_MAX).read_to_end(&mut bytes).is_ok());
    if !read {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    // A later `ready` replaces the snapshot; notes about the earlier one are out of date.
    let noted = text
        .lines()
        .find_map(|line| line.strip_prefix("ready_handoff_sha256: "));
    let snapshot = handoff.with_file_name(format!("{stem}.ready-snapshot.md"));
    if let (Some(noted), Ok(current)) = (noted, fs::read(&snapshot)) {
        let current: String = Sha256::digest(current)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if noted != current {
            return Vec::new();
        }
    }
    let notes: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with("ready_handoff_sha256: "))
        .collect();
    let mut page = vec![format!("== Late notes after ready ({})", sidecar.display())];
    page.extend(
        notes
            .iter()
            .take(SHOWN)
            .map(|line| format!("  {}", scrub(line).chars().take(160).collect::<String>())),
    );
    if notes.len() > SHOWN {
        page.push(format!(
            "  ... {} more late-note lines (see the file)",
            notes.len() - SHOWN
        ));
    }
    page
}
