//! Share immutable object classifications across claim and show reads.
use super::{
    super::{Object, Python, Result},
    deadline, lookup,
};
use crate::keeper_policy::refresh_preview::claim_landings::{
    project, sha, Candidates, Known, Projection,
};
use std::{collections::BTreeSet, path::Path};

const CACHE: &str = "_native_claim_classes";

/// Reuse matching observations and merge completed classifications under the interpreter lock.
pub(in super::super) fn classify(
    py: &Python,
    git: &Object<'_>,
    repo: &Object<'_>,
    path: &Path,
    timing: &Object<'_>,
    candidates: Candidates,
) -> Result<Projection> {
    let none = py.module("builtins")?.attr("None")?;
    let cache = repository_cache(py, git, repo, &none)?;
    let mut known = Known::new();
    if let Some(cache) = &cache {
        if cache.truth()? {
            let ids: BTreeSet<_> = candidates.values().flatten().filter_map(sha).collect();
            for id in ids {
                let classification = lookup(py, cache, id)?;
                if classification.value != none.value {
                    known.insert(id.to_owned(), classification.decode_json()?);
                }
            }
        }
    }
    let deadline = deadline(py, timing)?;
    let result = py.native(|| project(path, candidates, known, deadline));
    if let Some(cache) = cache {
        // Mutate the shared dictionary after I/O so overlapping reads cannot replace each other.
        cache.method("update", &[&py.json(&result.known)?])?;
    }
    Ok(result)
}

/// Keep claim observations in the adapter's repository and commit namespace.
fn repository_cache<'py>(
    py: &'py Python,
    git: &Object<'py>,
    repo: &Object<'py>,
    none: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let Some(cache) = adapter_namespace(py, git, CACHE, none)? else {
        return Ok(None);
    };
    cache.method("setdefault", &[repo, &py.dict()?]).map(Some)
}

/// Keep independent repository caches on the adapter that owns the Git reads.
pub(in super::super) fn adapter_namespace<'py>(
    py: &'py Python,
    git: &Object<'py>,
    name: &str,
    none: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let fields = py
        .module("builtins")?
        .method("getattr", &[git, &py.text("__dict__")?, none])?;
    if fields.value == none.value {
        return Ok(None);
    }
    fields
        .method("setdefault", &[&py.text(name)?, &py.dict()?])
        .map(Some)
}
