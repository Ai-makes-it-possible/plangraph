//! Warm hosted lane checks from one repository ref listing at the pinned tip.
use super::{observations::timeout, Object, Python, Result};
use crate::{
    deploy_manifest::stamp::object_id,
    keeper_policy::{lane_ancestry, merge_refresh::valid_ref},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

/// Read evidence for every relevant hosted branch once and fill Keeper's frozen lane cache.
pub(super) fn warm<'py>(
    py: &'py Python,
    scan: &Object<'py>,
    git: &Object<'py>,
    project: &Object<'py>,
    index: &Object<'py>,
    slugs: &BTreeSet<String>,
) -> Result<()> {
    let sources = py.module("plangraph.keeper.context_sources")?;
    let repo_ref = sources.method("_repo_ref", &[git, project])?;
    let repo = repo_ref.tuple_at(0)?;
    let Some(path): Option<String> = repo.decode_json()? else {
        return Ok(());
    };
    let reference = repo_ref.tuple_at(1)?;
    let reference = py.decode(&reference)?;
    let fresh = py.module("builtins")?.attr("True")?;
    let refs = sources.method("_refs", &[git, &repo, &fresh])?;
    index.method("__setitem__", &[&py.text("_lane_refs")?, &refs])?;
    if !refs.truth()? {
        return Ok(());
    }
    let names: Vec<String> = refs.tuple_at(0)?.decode_json()?;
    let remotes = py
        .module("builtins")?
        .method("list", &[&refs.tuple_at(1)?])?;
    let remotes: BTreeSet<String> = remotes.decode_json()?;
    let shas: BTreeMap<String, String> = refs.tuple_at(2)?.decode_json()?;
    let branches: Vec<_> = names
        .iter()
        .filter_map(|full| {
            hosted_branch(full, &reference, &remotes, slugs).map(|short| (full, short))
        })
        .collect();
    if branches.is_empty() || !remotes.contains("origin") {
        return Ok(());
    }
    let origin = sources.method(
        "_ok",
        &[git, &repo, &py.json(&["remote", "get-url", "origin"])?],
    )?;
    let Some(origin): Option<String> = origin.decode_json()? else {
        return Ok(());
    };
    let hosted = sources.method("_github_repo", &[&py.text(origin.trim())?])?;
    if !hosted.truth()? {
        return Ok(());
    }
    let target: Option<String> = index.method("get", &[&py.text("target")?])?.decode_json()?;
    let target = target
        .as_deref()
        .filter(|sha| object_id(sha))
        .unwrap_or(&reference);
    let tips: BTreeSet<_> = branches
        .iter()
        .filter_map(|(full, _)| shas.get(*full).cloned())
        .collect();
    let deadline = Instant::now() + Duration::from_secs_f64(timeout(py, 3.)?);
    let mut ancestry = py.native(|| {
        gix::open_opts(Path::new(&path), gix::open::Options::isolated())
            .ok()
            .and_then(|repo| lane_ancestry::codes(&repo, target, &tips, deadline))
            .unwrap_or_default()
            .into_iter()
            .map(|(sha, code)| (sha.to_owned(), Some(i32::from(code))))
            .collect::<BTreeMap<_, _>>()
    });
    let cache = scan.attr("_lanes")?;
    let git_read = sources.attr("_git")?;
    let closed_pr = sources.attr("_closed_lane_pr")?;
    for (full, short) in branches {
        if timeout(py, 1.)? <= 0. {
            break;
        }
        let tip = shas.get(full).map(String::as_str).unwrap_or(full);
        let code = if let Some(code) = ancestry.get(tip) {
            *code
        } else {
            let command = py.json(&[
                "merge-base",
                "--is-ancestor",
                "--end-of-options",
                tip,
                target,
            ])?;
            let code = git_read
                .call(&[git, &repo, &command], &[])?
                .tuple_at(0)?
                .decode_json()?;
            ancestry.insert(tip.to_owned(), code);
            code
        };
        if code != Some(1) {
            continue;
        }
        let resolved;
        let sha = if let Some(sha) = shas.get(full) {
            sha.as_str()
        } else {
            let resolve = py.json(&["rev-parse", "--verify", "--end-of-options", full])?;
            resolved = sources
                .method("_ok", &[git, &repo, &resolve])?
                .decode_json::<Option<String>>()?;
            resolved.as_deref().unwrap_or_default().trim()
        };
        if !object_id(sha) {
            continue;
        }
        let parts = [&repo, &hosted, &py.text(short)?, &py.text(sha)?];
        let identity = py.arguments(&parts)?;
        if !cache.method("__contains__", &[&identity])?.truth()? {
            let observation =
                closed_pr.call(&[git, parts[0], parts[1], parts[2], parts[3]], &[])?;
            cache.method("__setitem__", &[&identity, &observation])?;
        }
    }
    Ok(())
}

/// Match the branch and local/remote alias rules used by the frozen lane check.
fn hosted_branch<'a>(
    full: &'a str,
    reference: &str,
    remotes: &BTreeSet<String>,
    slugs: &BTreeSet<String>,
) -> Option<&'a str> {
    let remote = full.strip_prefix("refs/remotes/");
    let name = remote.or_else(|| full.strip_prefix("refs/heads/"))?;
    if !valid_ref(full) || reference == full || reference == name {
        return None;
    }
    let lowered = name.to_ascii_lowercase();
    if !slugs.iter().any(|slug| lowered.contains(slug)) {
        return None;
    }
    let (prefix, rest) = name.split_once('/').unwrap_or((name, ""));
    match remote {
        Some(_) if prefix != "origin" => None,
        Some(_) if remotes.contains(prefix) && !rest.is_empty() => Some(rest),
        _ => Some(name),
    }
}
