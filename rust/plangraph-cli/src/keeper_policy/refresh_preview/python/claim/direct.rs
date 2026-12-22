//! Resolve the show context before computing the displayed commit's merge proof.
use super::{cache, get, put};
use serde_json::{json, Value};
use std::path::PathBuf;

use super::super::{batch::invoke, Object, Python, Raw, Result};

/// Retain lane lookups and the raw delivery metadata shape used by show and brief.
pub(super) unsafe extern "C" fn work(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let fetch = args.tuple_at(2)?;
        let builtins = py.module("builtins")?;
        let no = builtins.attr("False")?;
        let fresh = if unsafe { (py.0.tuple_size)(args.value) } > 3 {
            args.tuple_at(3)?
        } else {
            no
        };
        let git = store.method("_adapter", &[&py.text("git")?])?;
        let key = get(py, &item, "key")?;
        let project = get(py, &item, "project")?;
        let sources = py.module("plangraph.keeper.context_sources")?;
        let repo_ref = sources.method("_repo_ref", &[&git, &project])?;
        let repo = repo_ref.tuple_at(0)?;
        let Some(path) = repo.decode_json::<Option<PathBuf>>()? else {
            return original.call_preserving_error(&[&store, &item, &fetch, &fresh], || Ok(()));
        };
        let reference = repo_ref.tuple_at(1)?;
        let timing = py.module("plangraph.keeper.timing")?;
        let manager = timing.method("outside_request_lock", &[])?;
        py.with(&manager, |_| {
            let none = builtins.attr("None")?;
            let commits = read_pinned(
                py, &sources, &git, &repo, &reference, &project, &key, &fetch,
            )?;
            let result = py.dict()?;
            if let Some(commits) = commits {
                let key = py.decode(&key)?;
                let limit = sources.attr("COMMIT_LIMIT")?.decode_json::<usize>()?;
                let mut projection = cache::classify(
                    py,
                    &git,
                    &repo,
                    &path,
                    &timing,
                    [(key.clone(), commits)].into(),
                )?;
                let mut shown = projection.deliveries.remove(&key).unwrap_or_default();
                shown.truncate(limit);
                if shown.is_empty() {
                    if let Some(commit) = projection.specs.get(&key) {
                        put(py, &result, super::HINT, &py.json(commit)?)?;
                    }
                }
                put(py, &result, "commits", &py.json(&shown)?)?;
            } else {
                put(py, &result, "commits", &none)?;
            }
            let closed = py.json(&json!([]))?;
            let lanes = sources
                .attr("open_lanes")?
                .call(&[&git, &project, &key, &fresh], &[("closed", &closed)])?;
            put(py, &result, "lanes", &lanes)?;
            if closed.truth()? {
                put(py, &result, "closed_pr_lanes", &closed)?;
            }
            Ok(result)
        })
        .map(Some)
    })
}

/// Resolve the fetched default tip before reading trailers, reverts and introducing merges.
#[allow(clippy::too_many_arguments)]
fn read_pinned<'py>(
    py: &'py Python,
    sources: &Object<'py>,
    git: &Object<'py>,
    repo: &Object<'py>,
    reference: &Object<'py>,
    project: &Object<'py>,
    key: &Object<'py>,
    fetch: &Object<'py>,
) -> Result<Option<Vec<Value>>> {
    if fetch.truth()?
        && git
            .attr("_maybe_fetch")?
            .call_preserving_error(&[repo], || Ok(()))?
            .is_none()
    {
        py.clear_exception();
    }
    let Some(head) = git
        .attr("ref_commit")?
        .call_preserving_error(&[repo, reference], || Ok(()))?
    else {
        py.clear_exception();
        return Ok(None);
    };
    if !head.truth()? {
        return Ok(None);
    }
    let builtins = py.module("builtins")?;
    sources
        .attr("plan_item_commits")?
        .call(
            &[git, project, key],
            &[
                ("fetch", &builtins.attr("False")?),
                ("limit", &builtins.attr("None")?),
                ("head", &head),
            ],
        )?
        .decode_json()
}
