//! Resolve the show context before computing the displayed commit's merge proof.
use super::{cache, get, put};
use crate::keeper_policy::refresh_preview::claim_landings::sha;
use serde_json::{json, Value};
use std::path::PathBuf;

use super::super::{batch::invoke, Object, Python, Raw, Result};

impl Python {
    /// Read trailers and reverts without resolving a merge for every matching commit.
    pub(in super::super) fn trailer_candidates(&self) -> Result<Object<'_>> {
        let sources = self.module("plangraph.keeper.context_sources")?;
        // The daemon's recorder keeps the Python function here; its own stand-in has no code.
        let saved = sources.attr_or_none("_plan_item_commits")?;
        let original = match saved.truth()? {
            true => saved,
            false => sources.attr("plan_item_commits")?,
        };
        let globals = original.attr("__globals__")?.method("copy", &[])?;
        let none = self.module("builtins")?.attr("None")?;
        put(self, &globals, "_merge_of", &self.select_page(&none)?)?;
        self.module("types")?
            .method("FunctionType", &[&original.attr("__code__")?, &globals])
    }
}

/// Retain lane lookups and the raw delivery metadata shape used by show and brief.
pub(super) unsafe extern "C" fn work(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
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
            return payload
                .tuple_at(0)?
                .call_preserving_error(&[&store, &item, &fetch, &fresh], || Ok(()));
        };
        let reference = repo_ref.tuple_at(1)?;
        let timing = py.module("plangraph.keeper.timing")?;
        let manager = timing.method("outside_request_lock", &[])?;
        py.with(&manager, |_| {
            let none = builtins.attr("None")?;
            let head = pin_default(&git, &repo, &reference, &fetch, py)?;
            let commits = head
                .as_ref()
                .map(|head| {
                    payload
                        .tuple_at(1)?
                        .call(
                            &[&git, &project, &key],
                            &[
                                ("fetch", &builtins.attr("False")?),
                                ("limit", &none),
                                ("head", head),
                            ],
                        )?
                        .decode_json::<Option<Vec<Value>>>()
                })
                .transpose()?
                .flatten();
            let result = py.dict()?;
            if let (Some(head), Some(commits)) = (head, commits) {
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
                let mut trailer = projection.specs.remove(&key).filter(|_| shown.is_empty());
                if let Some(commit) = shown.first_mut().or(trailer.as_mut()) {
                    annotate_merge(py, &sources, &git, &repo, &head, commit)?;
                }
                if let Some(commit) = trailer {
                    put(py, &result, super::HINT, &py.json(&commit)?)?;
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

/// Attach the pinned introducing merge only if its first parent lacked this commit.
fn annotate_merge<'py>(
    py: &'py Python,
    sources: &Object<'py>,
    git: &Object<'py>,
    repo: &Object<'py>,
    head: &Object<'py>,
    commit: &mut Value,
) -> Result<()> {
    let id = sha(commit).ok_or("invalid displayed landing commit")?;
    let merge: Value = sources
        .method("_merge_of", &[git, repo, head, &py.text(id)?])?
        .decode_json()?;
    let Some(landing) = sha(&merge) else {
        return Ok(());
    };
    if landing != id {
        // The ancestry intersection can also return a later merge of a commit already on main.
        let args = py.json(&json!([
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            id,
            format!("{landing}^1")
        ]))?;
        let status = sources
            .method("_git", &[git, repo, &args])?
            .tuple_at(0)?
            .decode_json::<Option<i32>>()?;
        if status != Some(1) {
            return Ok(());
        }
    }
    commit["merge"] = merge;
    Ok(())
}

/// Freeze the default commit before reading candidates and their introducing merge.
fn pin_default<'py>(
    git: &Object<'py>,
    repo: &Object<'py>,
    reference: &Object<'py>,
    fetch: &Object<'py>,
    py: &'py Python,
) -> Result<Option<Object<'py>>> {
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
    Ok(head.truth()?.then_some(head))
}
