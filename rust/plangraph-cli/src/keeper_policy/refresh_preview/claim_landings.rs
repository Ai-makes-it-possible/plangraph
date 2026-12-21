//! Classify default-branch claim candidates from immutable commit paths.
use crate::keeper_policy::deploy_snapshot::objects::Objects;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Instant,
};

pub(super) type Candidates = BTreeMap<String, Vec<Value>>;
pub(super) type Known = BTreeMap<String, bool>;

pub(super) struct Projection {
    pub(super) deliveries: Candidates,
    pub(super) specs: BTreeMap<String, Value>,
    pub(super) known: Known,
    pub(super) complete: bool,
}

/// Apply exact path checks once per object. Keep unobserved objects eligible as delivery.
pub(super) fn project(
    repo: &Path,
    mut deliveries: Candidates,
    mut known: Known,
    deadline: Instant,
) -> Projection {
    let mut seen = BTreeSet::new();
    let pending: Vec<_> = deliveries
        .values()
        .flatten()
        .filter_map(sha)
        .filter(|id| seen.insert(*id) && !known.contains_key(*id))
        .collect();
    known.retain(|id, _| seen.contains(id.as_str()));
    if !pending.is_empty() {
        if let Ok(mut objects) = Objects::open(repo, deadline) {
            for id in pending {
                if Instant::now() >= deadline {
                    break;
                }
                let mut saw_path = false;
                if let Ok(has_delivery) = objects.first_parent_has_path(id, |path| {
                    saw_path = true;
                    !is_spec_path(path)
                }) {
                    known.insert(id.to_owned(), saw_path && !has_delivery);
                }
            }
        }
    }
    let complete = known.len() == seen.len();
    let mut specs = BTreeMap::new();
    for (key, commits) in &mut deliveries {
        commits.retain(|commit| {
            if !sha(commit).is_some_and(|id| known.get(id) == Some(&true)) {
                return true;
            }
            specs.entry(key.clone()).or_insert_with(|| commit.clone());
            false
        });
    }
    Projection {
        deliveries,
        specs,
        known,
        complete,
    }
}

/// Read the immutable commit ID from a candidate while retaining its original metadata.
pub(super) fn sha(commit: &Value) -> Option<&str> {
    let id = commit.get("sha")?.as_str()?;
    (matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(id)
}

/// Format a spec landing from a classified commit object.
pub(super) fn spec_hint(commit: &Value) -> Option<String> {
    Some(format!("spec landed {}", &sha(commit)?[..8]))
}

/// Recognize specifications, changelog fragments and direct docs-map fragments.
pub(super) fn is_spec_path(path: &str) -> bool {
    path.starts_with("docs/specs/")
        || path.starts_with("changelog.d/")
        || path
            .strip_prefix("docs-map.d/")
            .is_some_and(|name| name.ends_with(".map") && !name.contains('/'))
}
