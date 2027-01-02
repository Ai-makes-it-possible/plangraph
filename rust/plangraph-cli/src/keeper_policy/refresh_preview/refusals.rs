//! Remember refusals that cannot have changed, so a later pass skips them without an evaluation.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

/// A remembered refusal is evaluated again after this long whatever its evidence says.
pub(super) const MAX_AGE_SECS: u64 = 6 * 3600;

/// Only reasons decided by the item row, the states of its dependencies and its fixed merge.
const STABLE_REASONS: [&str; 3] = ["open_dependency", "merged_pr_missing", "spec_only_landing"];

#[derive(Serialize, Deserialize)]
struct Entry {
    fingerprint: String,
    row: Value,
    at: u64,
}

#[derive(Default)]
pub(super) struct Memory {
    path: Option<PathBuf>,
    entries: BTreeMap<String, Entry>,
    /// Fingerprint of each row evaluated in this pass.
    seen: BTreeMap<String, String>,
    /// Remembered refusals this pass did not evaluate again.
    skipped: BTreeMap<String, Value>,
}

/// The identity of the evidence a refusal rests on: the Keeper row and the state of each dependency.
pub(super) fn fingerprint(row: &Value, dependencies: &[(String, String)]) -> String {
    let mut hash = Sha256::new();
    hash.update(row.to_string().as_bytes());
    for (key, state) in dependencies {
        hash.update(format!("\n{key}={state}").as_bytes());
    }
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn stable(reason: &str) -> bool {
    STABLE_REASONS.iter().any(|name| reason.starts_with(name))
}

impl Memory {
    /// A missing or unreadable file remembers nothing.
    pub(super) fn load(path: &Path) -> Self {
        let entries = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path: Some(path.to_owned()),
            entries,
            ..Self::default()
        }
    }

    pub(super) fn beside(cursor_state: &Path) -> PathBuf {
        let name = cursor_state
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        cursor_state.with_file_name(format!("{name}.refusals"))
    }

    /// Record the row's fingerprint. Returns the remembered refusal when nothing it rests on changed.
    pub(super) fn check(&mut self, key: &str, print: String, now: u64) -> Option<Value> {
        let hit = self
            .entries
            .get(key)
            .filter(|entry| {
                entry.fingerprint == print && now.saturating_sub(entry.at) < MAX_AGE_SECS
            })
            .map(|entry| entry.row.clone());
        match &hit {
            Some(row) => {
                self.skipped.insert(key.to_owned(), row.clone());
            }
            None => {
                self.seen.insert(key.to_owned(), print);
            }
        }
        hit
    }

    pub(super) fn active(&self) -> bool {
        self.path.is_some()
    }

    pub(super) fn skipped(&self) -> Vec<Value> {
        self.skipped.values().cloned().collect()
    }

    /// Keep the refusals of this pass that rest on stable evidence; drop every other key it saw.
    pub(super) fn settle(&mut self, listed: &[Value], closed: &BTreeSet<String>, now: u64) {
        for key in closed {
            self.entries.remove(key);
        }
        for (key, print) in std::mem::take(&mut self.seen) {
            self.entries.remove(&key);
            let row = listed
                .iter()
                .find(|row| row["key"].as_str() == Some(key.as_str()));
            if let Some(row) = row.filter(|row| stable(row["reason"].as_str().unwrap_or(""))) {
                self.entries.insert(
                    key,
                    Entry {
                        fingerprint: print,
                        row: row.clone(),
                        at: now,
                    },
                );
            }
        }
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let temporary = path.with_extension("refusals.tmp");
        let bytes = serde_json::to_vec(&self.entries).map_err(|error| error.to_string())?;
        fs::write(&temporary, bytes)
            .and_then(|()| fs::rename(&temporary, path))
            .map_err(|error| format!("store merge close refusals: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listed(key: &str, reason: &str) -> Value {
        json!({"key": key, "reason": reason})
    }

    #[test]
    fn an_unchanged_refusal_is_skipped_and_a_changed_one_is_evaluated_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("refusals");
        let mut memory = Memory::load(&path);
        let row = json!({"key": "demo:A", "state": "open"});
        let print = fingerprint(&row, &[("demo:B".into(), "open".into())]);
        assert!(memory.check("demo:A", print.clone(), 100).is_none());
        memory.settle(
            &[listed("demo:A", "open_dependency demo:B")],
            &BTreeSet::new(),
            100,
        );
        memory.save().unwrap();

        let mut later = Memory::load(&path);
        assert!(later.check("demo:A", print.clone(), 200).is_some());
        assert_eq!(later.skipped().len(), 1);
        let moved = fingerprint(&row, &[("demo:B".into(), "done".into())]);
        assert!(later.check("demo:A", moved, 200).is_none());
    }

    #[test]
    fn a_refusal_is_evaluated_again_after_its_age_and_a_closed_key_is_forgotten() {
        let mut memory = Memory::default();
        let print = fingerprint(&json!({"key": "demo:A"}), &[]);
        memory.check("demo:A", print.clone(), 0);
        memory.settle(
            &[listed("demo:A", "merged_pr_missing")],
            &BTreeSet::new(),
            0,
        );
        assert!(memory
            .check("demo:A", print.clone(), MAX_AGE_SECS - 1)
            .is_some());
        assert!(memory
            .check("demo:A", print.clone(), MAX_AGE_SECS)
            .is_none());
        memory.settle(&[], &BTreeSet::from(["demo:A".to_owned()]), MAX_AGE_SECS);
        assert!(memory.check("demo:A", print, MAX_AGE_SECS + 1).is_none());
    }

    #[test]
    fn only_refusals_decided_by_stable_evidence_are_remembered() {
        let mut memory = Memory::default();
        memory.check("demo:A", "p".into(), 0);
        memory.settle(&[listed("demo:A", "NO-WITNESS")], &BTreeSet::new(), 0);
        assert!(memory.check("demo:A", "p".into(), 1).is_none());
    }
}
