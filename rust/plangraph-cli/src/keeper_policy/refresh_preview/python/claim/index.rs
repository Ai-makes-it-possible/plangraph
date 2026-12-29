//! Prepare a shadow delivery index without modifying the raw evidence index.
use super::{cache, get, lanes, lookup, put, HINT};
use crate::keeper_policy::refresh_preview::claim_landings::{sha, Candidates};
use chrono::{DateTime, FixedOffset};
use serde_json::Value;
use std::path::PathBuf;

use super::super::{batch::invoke, Object, Python, Raw, Result};

const PROJECTION: &str = "_native_claim_projection";

/// Feed existing lane, PR and decision-only logic the delivery-only commit groups.
pub(super) unsafe extern "C" fn delivery(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let indexes = args.tuple_at(1)?;
        let key = args.tuple_at(2)?;
        let home = args.tuple_at(3)?;
        let book = args.tuple_at(4)?;
        let (namespace, bare): (Option<String>, Option<String>) = py
            .module("plangraph.keeper.context_sources")?
            .method("_split", &[&key])?
            .decode_json()?;
        if namespace.is_none() {
            return original
                .call_preserving_error(&[&store, &indexes, &key, &home, &book], || Ok(()));
        }
        let overlay = indexes.method("copy", &[])?;
        let names: Vec<String> = py
            .module("builtins")?
            .method("list", &[&indexes])?
            .decode_json()?;
        let key_text = py.decode(&key)?;
        let home_text = py.decode(&home)?;
        let git = store.method("_adapter", &[&py.text("git")?])?;
        let mut best = None;
        for name in names {
            let index = get(py, &indexes, &name)?;
            if !index.truth()? || lookup(py, &index, "origin_stale")?.truth()? {
                continue;
            }
            let Some(projection) = prepare(py, &git, &name, &index)? else {
                continue;
            };
            put(py, &overlay, &name, &projection.tuple_at(0)?)?;
            let specs = projection.tuple_at(1)?;
            let local = name == home_text;
            let keys = [Some(&*key_text), if local { bare.as_deref() } else { None }];
            let order = lookup(py, &index, "order")?;
            let mut top: Option<(u64, Value)> = None;
            for name in keys.into_iter().flatten() {
                if let Some(commit) = lookup(py, &specs, name)?.decode_json::<Option<Value>>()? {
                    let rank = commit_rank(py, &order, &commit)?;
                    if top.as_ref().is_none_or(|(current, _)| rank < *current) {
                        top = Some((rank, commit));
                    }
                }
            }
            if let Some((_, commit)) = top {
                let date = commit["date"]
                    .as_str()
                    .and_then(|date| DateTime::<FixedOffset>::parse_from_rfc3339(date).ok());
                let rank = (date, local);
                if best.as_ref().is_none_or(|(current, _)| rank > *current) {
                    best = Some((rank, commit));
                }
            }
        }
        let result =
            original.call_preserving_error(&[&store, &overlay, &key, &home, &book], || Ok(()))?;
        if let Some(work) = &result {
            lanes::scope_work(py, &store, &key_text, work)?;
        }
        if let (Some(work), Some((_, commit))) = (&result, best) {
            if !lookup(py, work, "commits")?.truth()? {
                put(py, work, HINT, &py.json(&commit)?)?;
            }
        }
        Ok(result)
    })
}

/// Follow the same repository-local order used by the existing delivery index.
fn commit_rank(py: &Python, order: &Object<'_>, commit: &Value) -> Result<u64> {
    if let (Some(id), true) = (sha(commit), order.truth()?) {
        Ok(lookup(py, order, id)?
            .decode_json::<Option<u64>>()?
            .unwrap_or_default())
    } else {
        Ok(0)
    }
}

/// Reuse immutable classifications between index generations and retain partial results.
fn prepare<'py>(
    py: &'py Python,
    git: &Object<'py>,
    name: &str,
    index: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let previous = lookup(py, index, PROJECTION)?;
    if previous.truth()? {
        return Ok(Some(previous));
    }
    let sources = py.module("plangraph.keeper.context_sources")?;
    let repo = sources
        .method("_repo_ref", &[git, &py.text(name)?])?
        .tuple_at(0)?;
    let Some(path) = repo.decode_json::<Option<PathBuf>>()? else {
        return Ok(None);
    };
    let candidates = get(py, index, "commits")?.decode_json::<Candidates>()?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let timing = py.module("plangraph.keeper.timing")?;
    let manager = timing.method("outside_request_lock", &[])?;
    let result = py.with(&manager, |_| {
        cache::classify(py, git, &repo, &path, &timing, candidates)
    })?;
    let published = lookup(py, index, PROJECTION)?;
    if published.truth()? {
        return Ok(Some(published));
    }
    let ready = index.method("copy", &[])?;
    put(py, &ready, "commits", &py.json(&result.deliveries)?)?;
    let projection = py.arguments(&[&ready, &py.json(&result.specs)?])?;
    if result.complete {
        put(py, index, PROJECTION, &projection)?;
    }
    Ok(Some(projection))
}
