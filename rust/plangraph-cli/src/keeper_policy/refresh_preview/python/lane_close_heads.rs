//! The branch heads whose closed pull request the shared observation verified.
use super::{Object, Python, Result};
use serde_json::Value;
use std::collections::BTreeSet;

/// The `(branch, head)` pairs of one repository whose closed pull request was verified.
pub(super) fn closed_heads(
    py: &Python,
    cache: &Object<'_>,
    repo: &str,
) -> Result<BTreeSet<(String, String)>> {
    let items = cache.method("items", &[])?;
    let rows: Vec<(Vec<String>, Value)> = py
        .module("builtins")?
        .method("list", &[&items])?
        .decode_json()?;
    Ok(rows
        .into_iter()
        .filter(|(_, pr)| pr.as_u64().is_some_and(|number| number > 0))
        .filter_map(|(identity, _)| match <[String; 4]>::try_from(identity) {
            Ok([path, _, branch, head]) if path == repo => Some((branch, head)),
            _ => None,
        })
        .collect())
}

/// Heads for refs listed without their commit, resolved as the observation resolves them. Only a
/// verified closed head is returned: any other such ref stays unresolved, so its class is unknown.
pub(super) fn resolve_closed<'a>(
    py: &Python,
    sources: &Object<'_>,
    (git, repo, resolved): (&Object<'_>, &Object<'_>, &Object<'_>),
    unlisted: impl Iterator<Item = &'a String>,
    closed: &BTreeSet<(String, String)>,
) -> Result<Vec<(String, String)>> {
    let mut found = Vec::new();
    for full in unlisted {
        let reference = py.text(full)?;
        let sha = sources.method("_snapshot_sha", &[git, repo, &reference, resolved])?;
        if let Some(sha) = sha.decode_json::<Option<String>>()? {
            if closed.iter().any(|(_, head)| *head == sha) {
                found.push((full.clone(), sha));
            }
        }
    }
    Ok(found)
}
