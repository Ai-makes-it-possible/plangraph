//! The `Late notes` lines of `resume-digest`: what the predecessor changed in its handoff
//! or card after `ready`, read from `<handoff stem>.late-notes.md` next to the handoff of
//! the role's newest launch record. Notes are shown only for the ready marker they name,
//! after its pair has been verified again.

use crate::handoff_check::scrub;
use pg_worker_core::{
    ready_pair::{guard_dir, sidecar_of, verify, Marker, SIDECAR_KEY},
    session_live::newest_launch_record,
};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// The most late-note lines the page shows.
const SHOWN: usize = 40;
const READ_MAX: u64 = 1 << 20;

/// The handoff the role's newest launch record names, ordered as the restart orders them.
pub(super) fn handoff_of(routing: &Path, home: &Path, role: &str) -> Option<PathBuf> {
    let record = newest_launch_record(
        &routing.join("launch").join(format!("{role}.json")),
        &|path| serde_json::from_slice::<Value>(&fs::read(path).ok()?).ok(),
    )?;
    let handoff = record["handoff"].as_str().filter(|h| !h.is_empty())?;
    Some(match handoff.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => Path::new(record["cwd"].as_str().unwrap_or(".")).join(handoff),
    })
}

/// `handoff` without the mark of a ready snapshot.
pub(super) fn original_of(handoff: &Path) -> PathBuf {
    let stem = handoff.file_stem().unwrap_or_default().to_string_lossy();
    let stem = stem.strip_suffix(".ready-snapshot").unwrap_or(&stem);
    handoff.with_file_name(format!("{stem}.md"))
}

/// The page lines; empty when there is no late note for the current ready marker.
pub fn section(routing: &Path, home: &Path, role: &str) -> Vec<String> {
    let Some(handoff) = handoff_of(routing, home, role) else {
        return Vec::new();
    };
    let sidecar = sidecar_of(&original_of(&handoff));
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
    let Some((first, rest)) = text.split_once('\n') else {
        return Vec::new();
    };
    // A later `ready` replaces the marker; notes about an earlier one are out of date.
    let Some(marker) = first
        .strip_prefix(SIDECAR_KEY)
        .and_then(|sha| Marker::find(&guard_dir(home), sha.trim()))
    else {
        return Vec::new();
    };
    match verify(&marker.doc) {
        Ok(pair) => {
            let own = sidecar_of(&pair.original_handoff);
            if fs::canonicalize(own).ok() != fs::canonicalize(&sidecar).ok() {
                return Vec::new();
            }
        }
        Err(why) => {
            return vec![format!(
                "== Late notes after ready: not shown, the ready pair does not verify: {}",
                scrub(&why)
            )]
        }
    }
    // Redacted as one text, so a value wrapped over lines is seen whole.
    let redacted = pg_worker_core::redact::redact(rest);
    let notes: Vec<&str> = redacted
        .lines()
        .filter(|line| !line.trim().is_empty())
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
