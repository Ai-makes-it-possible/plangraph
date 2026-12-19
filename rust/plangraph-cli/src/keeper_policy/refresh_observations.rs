//! Prepare ordinary deployment and lane observations once per pinned Keeper repository.
use super::{deploy_snapshot, lane_ancestry};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
pub(super) struct Request {
    repo: Option<PathBuf>,
    project: String,
    head: Option<String>,
    adapter: String,
    adapter_fields: BTreeSet<String>,
    history: Value,
    trailed: Value,
    commits: BTreeMap<String, Vec<Value>>,
    order: BTreeMap<String, u64>,
    items: BTreeMap<String, Item>,
    previous: Vec<((String, String), Value)>,
    #[serde(default)]
    memo: Vec<(String, Value)>,
    enabled: Option<bool>,
    timeout_seconds: Option<f64>,
}

#[derive(Deserialize)]
struct Item {
    description: Option<String>,
    note: Option<String>,
}

impl Request {
    /// Export only complete native observations; all other reads retain their established paths.
    pub(super) fn read(self) -> Value {
        self.observe(true)
    }

    /// Reuse pinned proofs and optionally compute the standalone lane memo.
    pub(super) fn observe(self, include_ancestry: bool) -> Value {
        let prior: BTreeMap<_, _> = self
            .previous
            .iter()
            .filter(|((project, _), _)| project == &self.project)
            .map(|((_, key), record)| (key.as_str(), record))
            .collect();
        let empty =
            || json!({"ancestry": {}, "deployments": {}, "previous": prior, "memo": self.memo});
        let (Some(repo), Some(head)) = (&self.repo, &self.head) else {
            return empty();
        };
        if self.enabled == Some(false) || self.adapter != "plangraph.keeper.evidence_git.GitAdapter"
        {
            return empty();
        }
        let budget = self.timeout_seconds.unwrap_or(180.).clamp(0., 180.);
        let started = Instant::now();
        let time_limit = started + Duration::from_secs_f64(budget * 0.9);
        let lane_time = time_limit.min(started + Duration::from_secs(20));
        let mut slugs = BTreeSet::new();
        let mut input = BTreeMap::new();
        let mut records = BTreeMap::new();
        let mut deployments = BTreeMap::new();
        for (key, item) in &self.items {
            let Some(bare) = item_id(key) else { continue };
            let commits = self.delivery(key, bare);
            if commits.is_empty() {
                continue;
            }
            slugs.insert(bare.to_ascii_lowercase());
            let text = format!(
                "{}\n{}",
                item.description.as_deref().unwrap_or(""),
                item.note.as_deref().unwrap_or("")
            );
            if self.adapter_fields.contains("deploy_changes")
                || text
                    .lines()
                    .filter_map(|line| line.trim_start().strip_prefix("Merge-Repo:"))
                    .any(|hint| hint.trim() != self.project)
            {
                continue;
            }
            if let Some(record) = prior.get(key.as_str()).filter(|record| {
                !record["changes"].is_null()
                    && record["text"] == text
                    && record["token"]
                        .as_array()
                        .is_some_and(|token| token.len() == 3)
                    && record["commits"]
                        .as_array()
                        .is_some_and(|previous| previous.iter().eq(commits.iter().copied()))
            }) {
                let mut proof = (*record).clone();
                proof["token"][0] = json!(head);
                deployments.insert(key, proof);
                continue;
            }
            input.insert(key, explicit_hosts(&text));
            records.insert(key, (text, commits));
        }
        let ancestry =
            if include_ancestry && !self.adapter_fields.contains("_run") && !slugs.is_empty() {
                lane_ancestry::memo(repo, head, &slugs, lane_time).unwrap_or_default()
            } else {
                BTreeMap::new()
            };
        if !input.is_empty() {
            let facts: serde_json::Result<deploy_snapshot::Request> =
                serde_json::from_value(json!({
                    "repo": repo, "head": head, "history": self.history,
                    "trailed": self.trailed, "items": input,
                }));
            if let Ok(Ok(snapshot)) = facts.map(|request| request.read_until(time_limit)) {
                for (key, (text, commits)) in records {
                    if let Some(proof) = snapshot["proofs"].get(key) {
                        deployments.insert(
                            key,
                            json!({
                                "text": text, "commits": commits,
                                "token": proof[0], "changes": proof[1],
                            }),
                        );
                    }
                }
            }
        }
        let mut previous: BTreeMap<_, _> = prior;
        previous.extend(deployments.iter().map(|(key, value)| (key.as_str(), value)));
        let new_keys: BTreeSet<_> = ancestry.keys().map(String::as_str).collect();
        let additions = ancestry
            .iter()
            .map(|(key, value)| (key.clone(), json!(value)));
        let mut memo: Vec<_> = self
            .memo
            .into_iter()
            .filter(|(key, _)| !new_keys.contains(key.as_str()))
            .chain(additions)
            .collect();
        memo.drain(..memo.len().saturating_sub(40_000));
        json!({"ancestry": ancestry, "deployments": deployments, "previous": previous, "memo": memo})
    }

    /// Follow the index's qualified and bare matching and commit ordering.
    fn delivery(&self, key: &str, bare: &str) -> Vec<&Value> {
        let mut unique = BTreeMap::new();
        for name in [key, bare] {
            for commit in self.commits.get(name).into_iter().flatten() {
                if let Some(sha) = commit["sha"].as_str() {
                    unique.insert(sha, commit);
                }
            }
        }
        let mut ordered: Vec<_> = unique.into_iter().collect();
        ordered.sort_by_key(|(sha, _)| self.order.get(*sha).copied().unwrap_or_default());
        ordered.into_iter().map(|(_, commit)| commit).collect()
    }
}

/// Match the Keeper's qualified or bare key grammar before using it in a scan.
pub(super) fn item_id(key: &str) -> Option<&str> {
    let valid = |word: &str| {
        !word.is_empty()
            && word
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    };
    match key.split_once(':') {
        Some((project, item)) if valid(project) && valid(item) => Some(item),
        None if valid(key) => Some(key),
        _ => None,
    }
}

/// Recognize the same explicit host tokens as the existing deployment reader.
fn explicit_hosts(text: &str) -> bool {
    text.lines().any(|line| {
        let Some((label, names)) = line.trim_start_matches([' ', '\t']).split_once(':') else {
            return false;
        };
        label.eq_ignore_ascii_case("Deploy-Hosts")
            && names
                .split(|c: char| c.is_whitespace() || c == ',')
                .any(|name| {
                    !name.is_empty()
                        && name
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
                })
    })
}
