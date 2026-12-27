//! Resolve checkout facts locally and prefer recorded roles over branch inference.
use super::Cursor;
use pg_worker_core::{
    resource_history::harness::{session_tag, Session},
    run::{record::valid_item_key, review_signal::is_origin_copy},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Instant,
};

/// Read a small metadata file locally.
fn text(path: &Path, limit: u64) -> Option<String> {
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit)
        .then(|| String::from_utf8(bytes).ok())
        .flatten()
}

/// Walk to the checkout root and resolve a linked worktree's own HEAD.
pub(crate) fn branch(folder: &Path) -> Option<(&Path, String)> {
    let (root, marker) = folder
        .ancestors()
        .take(32)
        .map(|at| (at, at.join(".git")))
        .find(|(_, marker)| marker.exists())?;
    let git = if marker.is_dir() {
        marker
    } else {
        root.join(text(&marker, 4096)?.strip_prefix("gitdir: ")?.trim())
    };
    let head = text(&git.join("HEAD"), 4096)?;
    Some((
        root,
        head.trim().strip_prefix("ref: refs/heads/")?.to_owned(),
    ))
}

/// Recognize the operator's batch writer branch convention.
pub(crate) fn writer_branch(branch: &str) -> bool {
    branch
        .strip_prefix("codex/batch-")
        .is_some_and(|name| !name.is_empty())
}

/// Only the batch branch and a singular, structured brief key are used for fallback attribution.
pub(super) fn identify(cwd: &Path, summary: &mut Session) {
    let Some((root, branch)) = branch(cwd) else {
        return;
    };
    if !writer_branch(&branch) {
        return;
    }
    summary.branch = Some(branch);
    if summary.role.is_none() {
        summary.role = Some("implement".into());
    }
    if let Some(brief) = text(&root.join("BRIEF.md"), 256 * 1024) {
        let keys = pg_worker_core::test_postgres::brief_keys(&brief);
        if let [key] = keys.as_slice() {
            summary.item = Some(key.clone());
        }
    }
}

/// Reuse recorded identities to preserve review and coordination roles and item bindings.
pub(super) fn roles(state: &Path, cursors: &mut BTreeMap<PathBuf, Cursor>, until: Instant) {
    if cursors.is_empty() {
        return;
    }
    let Ok(entries) = fs::read_dir(state.join("runs")) else {
        return;
    };
    let wanted: std::collections::BTreeSet<_> = cursors
        .values()
        .map(|cursor| cursor.summary.id.clone())
        .collect();
    let mut known = BTreeMap::new();
    for entry in entries.flatten() {
        if Instant::now() >= until {
            break;
        }
        let Some(input) = text(&entry.path().join("record.json"), 1024 * 1024) else {
            continue;
        };
        let Ok(run) = serde_json::from_str::<Value>(&input) else {
            continue;
        };
        if is_origin_copy(&run) {
            continue;
        }
        let Some(id) = run["session_id"]
            .as_str()
            .map(session_tag)
            .filter(|id| wanted.contains(id))
        else {
            continue;
        };
        let Some(role) = run["role"].as_str() else {
            continue;
        };
        let item = run["item_key"]
            .as_str()
            .filter(|key| valid_item_key(key))
            .map(str::to_owned);
        let candidate = (role.to_owned(), item);
        known
            .entry(id)
            .and_modify(|found| {
                if *found != Some(candidate.clone()) {
                    *found = None;
                }
            })
            .or_insert(Some(candidate));
    }
    for cursor in cursors.values_mut() {
        if let Some(found) = known.get(&cursor.summary.id) {
            let (role, item) = found.clone().unwrap_or_else(|| ("unknown".into(), None));
            cursor.summary.role = Some(role);
            cursor.summary.item = item;
        }
    }
}
