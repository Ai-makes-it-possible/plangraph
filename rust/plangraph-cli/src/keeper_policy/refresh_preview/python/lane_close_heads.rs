//! The branch heads whose closed pull request the shared observation verified.
use super::{Heads, Object, Python, Result};
use serde_json::Value;
use std::collections::BTreeSet;

/// The ref listing as `context_sources._refs` returns it, without its resolution cache.
pub(in super::super::super) fn heads(py: &Python, snapshot: &Object<'_>) -> Result<Heads> {
    let remotes = py
        .module("builtins")?
        .method("list", &[&snapshot.tuple_at(1)?])?;
    Ok(Heads {
        names: snapshot.tuple_at(0)?.decode_json()?,
        remotes: remotes.decode_json()?,
        shas: snapshot.tuple_at(2)?.decode_json()?,
    })
}

/// The hosted repository that `origin` names now; `None` when there is none the forge serves.
pub(in super::super::super) fn hosted(
    py: &Python,
    sources: &Object<'_>,
    git: &Object<'_>,
    repo: &Object<'_>,
    remotes: &BTreeSet<String>,
) -> Result<Option<String>> {
    if !remotes.contains("origin") {
        return Ok(None);
    }
    let command = py.json(&["remote", "get-url", "origin"])?;
    let origin: Option<String> = sources
        .method("_ok", &[git, repo, &command])?
        .decode_json()?;
    let Some(origin) = origin else {
        return Ok(None);
    };
    sources
        .method("_github_repo", &[&py.text(origin.trim())?])?
        .decode_json()
}

/// The `(branch, head)` pairs whose closed pull request was verified on this hosted repository.
pub(super) fn closed_heads(
    py: &Python,
    cache: &Object<'_>,
    repo: &str,
    hosted: Option<&str>,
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
            Ok([path, named, branch, head]) if path == repo && Some(named.as_str()) == hosted => {
                Some((branch, head))
            }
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
