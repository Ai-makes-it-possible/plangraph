//! Partition default-branch claim and show candidates by committed paths.
use super::deploy_snapshot::objects::Objects;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
pub(super) struct Request {
    repo: PathBuf,
    commits: BTreeMap<String, Vec<Value>>,
    key: Option<String>,
    limit: Option<usize>,
    #[serde(default)]
    known: BTreeMap<String, bool>,
}

impl Request {
    /// Keep ordered delivery candidates and return the first verified spec landing per key.
    pub(super) fn read(mut self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(4);
        let shas: BTreeSet<_> = self.commits.values().flatten().filter_map(sha).collect();
        self.known.retain(|id, _| shas.contains(id.as_str()));
        if let Ok(mut objects) = Objects::open(&self.repo, deadline) {
            for &id in &shas {
                if self.known.contains_key(id) {
                    continue;
                }
                let mut saw_path = false;
                if let Ok(has_delivery) = objects.first_parent_has_path(id, |path| {
                    saw_path = true;
                    !is_spec_path(path)
                }) {
                    self.known.insert(id.to_owned(), saw_path && !has_delivery);
                }
            }
        }
        let complete = self.known.len() == shas.len();

        let mut spec_hints = BTreeMap::new();
        for (key, commits) in &mut self.commits {
            commits.retain(|commit| {
                let Some(id) = sha(commit).filter(|id| self.known.get(*id) == Some(&true)) else {
                    return true;
                };
                spec_hints
                    .entry(key.clone())
                    .or_insert_with(|| format!("spec landed {}", &id[..8]));
                false
            });
        }
        if let Some(key) = self.key {
            let mut commits = self.commits.remove(&key).unwrap_or_default();
            if let Some(limit) = self.limit {
                commits.truncate(limit);
            }
            let mut work = json!({ "commits": commits });
            if let Some(hint) = spec_hints.remove(&key) {
                work["spec_landed"] = json!(hint);
            }
            return work;
        }
        json!({
            "claim_commits": self.commits,
            "spec_hints": spec_hints,
            "claim_landings_complete": complete,
            "classified_landings": self.known,
        })
    }
}

/// Read the immutable commit ID from a candidate while retaining its original metadata.
fn sha(commit: &Value) -> Option<&str> {
    let id = commit.get("sha")?.as_str()?;
    (matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(id)
}

/// Recognize specification paths and the metadata that ships with a specification.
pub(super) fn is_spec_path(path: &str) -> bool {
    path == ".docs-map"
        || ["docs/specs/", "changelog.d/", "docs-map.d/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
}
