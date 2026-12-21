//! Resolve the show context before computing the displayed commit's merge proof.
use super::{deadline, get, put};
use crate::keeper_policy::refresh_preview::claim_landings::{project as partition, sha, spec_hint};
use serde_json::{json, Value};
use std::path::PathBuf;

use super::super::{batch::invoke, Object, Python, Raw, Result};

/// Reuse the trailer and revert lookup with merge annotation disabled in its private globals.
pub(super) fn candidate_reader(py: &Python) -> Result<Object<'_>> {
    let original = py
        .module("plangraph.keeper.context_sources")?
        .attr("plan_item_commits")?;
    let globals = original.attr("__globals__")?.method("copy", &[])?;
    let none = py.module("builtins")?.attr("None")?;
    put(py, &globals, "_merge_of", &py.select_page(&none)?)?;
    py.module("types")?
        .method("FunctionType", &[&original.attr("__code__")?, &globals])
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
            let reader = payload.tuple_at(1)?;
            let candidates = reader.call(
                &[&git, &project, &key],
                &[("fetch", &fetch), ("limit", &none), ("head", &none)],
            )?;
            let result = py.dict()?;
            let commits = candidates.decode_json::<Option<Vec<Value>>>()?;
            if let Some(commits) = commits {
                let key = py.decode(&key)?;
                let limit = sources.attr("COMMIT_LIMIT")?.decode_json::<usize>()?;
                let deadline = deadline(py, &timing)?;
                let mut projection = py.native(|| {
                    partition(
                        &path,
                        [(key.clone(), commits)].into(),
                        Default::default(),
                        deadline,
                    )
                });
                let mut shown = projection.deliveries.remove(&key).unwrap_or_default();
                shown.truncate(limit);
                if let Some(commit) = shown.first_mut() {
                    if let Some(id) = sha(commit) {
                        let merge = sources
                            .method("_merge_of", &[&git, &repo, &reference, &py.text(id)?])?
                            .decode_json::<Option<Value>>()?;
                        if let Some(merge) = merge {
                            commit["merge"] = merge;
                        }
                    }
                }
                put(py, &result, "commits", &py.json(&shown)?)?;
                if let Some(hint) = projection.specs.get(&key).and_then(spec_hint) {
                    put(py, &result, super::HINT, &py.text(&hint)?)?;
                }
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
