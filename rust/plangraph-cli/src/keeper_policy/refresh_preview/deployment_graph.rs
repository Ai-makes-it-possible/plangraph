//! The native eligibility overlay for explicit deployed dependencies.
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Requirements = BTreeMap<String, BTreeSet<String>>;

/// Keep the legacy dependency rule and additionally require effective deployed on selected edges.
pub(super) fn unsatisfied<'a>(
    requirements: &'a Requirements,
    key: &str,
) -> impl Iterator<Item = &'a str> {
    requirements
        .get(key)
        .into_iter()
        .flatten()
        .map(String::as_str)
}

/// Exclude lanes whose remaining work cannot start until a completed dependency deploys.
pub(super) fn waiting_on_deploy(
    items: &[serde_json::Value],
    edges: &Requirements,
) -> BTreeSet<String> {
    use std::collections::VecDeque;
    let mut states = BTreeMap::new();
    let mut dependents = BTreeMap::<&str, Vec<&str>>::new();
    for row in items {
        let Some(key) = row["key"].as_str() else {
            continue;
        };
        states.insert(key, row["state"].as_str());
        for dep in row["depends_on"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
        {
            dependents.entry(dep).or_default().push(key);
        }
    }
    let mut waiting = BTreeSet::new();
    let mut queue = VecDeque::new();
    for (source, targets) in edges {
        if targets.iter().any(|target| {
            matches!(
                states.get(target.as_str()),
                Some(Some("done" | "cancelled"))
            )
        }) {
            queue.push_back(source.as_str());
        }
    }
    while let Some(key) = queue.pop_front() {
        if matches!(states.get(key), Some(Some("done" | "cancelled")))
            || !waiting.insert(key.to_owned())
        {
            continue;
        }
        queue.extend(dependents.get(key).into_iter().flatten().copied());
    }
    waiting
}
