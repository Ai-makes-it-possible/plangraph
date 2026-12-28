//! What an open pull request list that cannot be read costs: its refusal names the pull request
//! and both commits, and the repository stops only the items whose landing it holds.
mod reuse;
#[cfg(test)]
mod tests;
pub(in crate::keeper_policy::refresh_preview) use reuse::{take_reuse, work_index, Reuse};

use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::refresh_preview::observations::timeout;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The index reason of a listed head that the incremental read did not find.
pub(in crate::keeper_policy::refresh_preview) const HEAD_UNAVAILABLE: &str =
    "PR head commit unavailable";
/// Index reasons that concern the pull request list alone; the git history was read.
const LIST_FAILURES: [&str; 3] = [
    HEAD_UNAVAILABLE,
    "PR head fetch failed",
    "open PR inventory unavailable",
];
const NAMED: usize = 3;

static SCAN_PROJECTS: MethodDef = method(c"native_close_scan_projects", scan_projects);

/// Narrow the scan list of one item in the frozen close.
pub(super) fn install(py: &Python) -> Result<()> {
    let class = py
        .module("plangraph.keeper.store_waiver")?
        .attr("WaiverMixin")?;
    let original = class
        .attr("__dict__")?
        .method("__getitem__", &[&py.text("_scan_projects")?])?;
    let descriptor = py.module("functools")?.attr("partialmethod")?;
    if py
        .module("builtins")?
        .method("isinstance", &[&original, &descriptor])?
        .truth()?
    {
        return Ok(());
    }
    let gate = py.scoped_callable(&SCAN_PROJECTS, &original)?;
    class.set("_scan_projects", &descriptor.call(&[&gate], &[])?)
}

/// Arguments: store, item.
unsafe extern "C" fn scan_projects(original: Raw, arguments: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let Some(projects) = original.call_preserving_error(&[&store, &item], || Ok(()))? else {
            return Ok(None);
        };
        if !store.attr_or_none("_frozen_lanes")?.truth()? {
            return Ok(Some(projects));
        }
        let errors: Option<BTreeMap<String, String>> =
            store.attr_or_none("_merge_scan_errors")?.decode_json()?;
        let errors = errors.unwrap_or_default();
        let unlisted = |project: &String| {
            errors
                .get(project)
                .is_some_and(|reason| LIST_FAILURES.iter().any(|known| reason.starts_with(known)))
        };
        let names: Vec<String> = projects.decode_json()?;
        if !names.iter().any(unlisted) {
            return Ok(Some(projects));
        }
        let key = item.method("__getitem__", &[&py.text("key")?])?;
        let mut kept = Vec::new();
        for name in names {
            if !unlisted(&name) || !holds_nothing(py, &store, &name, &key) {
                kept.push(name);
            }
        }
        py.json(&json!(kept)).map(Some)
    })
}

/// Whether the git history that was read for `project` has no landing of `key`. Anything that
/// cannot be read answers `false`, so that the project keeps refusing the item.
fn holds_nothing<'py>(
    py: &'py Python,
    store: &Object<'py>,
    project: &str,
    key: &Object<'py>,
) -> bool {
    read_no_landing(py, store, project, key).unwrap_or_else(|_| {
        py.clear_exception();
        false
    })
}

fn read_no_landing<'py>(
    py: &'py Python,
    store: &Object<'py>,
    project: &str,
    key: &Object<'py>,
) -> Result<bool> {
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let sources = py.module("plangraph.keeper.context_sources")?;
    let name = py.text(project)?;
    let cache = git.attr_or_none("_context_work_index")?;
    if !cache.truth()? {
        return Ok(false);
    }
    let pair = sources.method("_repo_ref", &[&git, &name])?;
    let hit = cache.method("get", &[&pair])?;
    if !hit.truth()? {
        return Ok(false);
    }
    let index = hit.tuple_at(1)?;
    let field = |name: &str| index.method("get", &[&py.text(name)?]);
    if field("origin_stale")?.truth()? {
        return Ok(false);
    }
    let repo = git.method("repo_path", &[&name])?;
    let tip = git.method("ref_commit", &[&repo, &field("ref")?])?;
    if tip.decode_json::<Value>()? != field("target")?.decode_json::<Value>()? {
        return Ok(false);
    }
    let none = py.module("builtins")?.attr("None")?;
    let work = sources
        .attr("indexed_work")?
        .call(&[&index, key], &[("limit", &none)])?;
    let commits: Option<Vec<Value>> = work
        .method("__getitem__", &[&py.text("commits")?])?
        .decode_json()?;
    let parts: Vec<Value> = sources
        .method("indexed_parts", &[&index, key])?
        .decode_json()?;
    Ok(commits.is_some_and(|commits| commits.is_empty()) && parts.is_empty())
}

/// The reason with each listed head that `index` lacks and the commit of its pull ref, or the
/// bare reason when they cannot be read.
pub(in crate::keeper_policy::refresh_preview) fn named<'py>(
    py: &'py Python,
    git: &Object<'py>,
    project: &Object<'py>,
    index: &Object<'py>,
) -> String {
    unread_heads(py, git, project, index).unwrap_or_else(|_| {
        py.clear_exception();
        HEAD_UNAVAILABLE.into()
    })
}

fn unread_heads<'py>(
    py: &'py Python,
    git: &Object<'py>,
    project: &Object<'py>,
    index: &Object<'py>,
) -> Result<String> {
    let repo = git.method("repo_path", &[project])?;
    let seconds = timeout(py, 10.)?;
    if seconds <= 0. {
        return Ok(HEAD_UNAVAILABLE.into());
    }
    let yes = py.module("builtins")?.attr("True")?;
    let command = py.json(&json!([
        "gh",
        "pr",
        "list",
        "--state",
        "open",
        "--limit",
        "10000",
        "--json",
        "number,headRefOid,headRefName"
    ]))?;
    let listing = reuse::runner(py)?.call_unprinted(
        &[&command],
        &[
            ("cwd", &repo),
            ("capture_output", &yes),
            ("text", &yes),
            ("timeout", &py.json(&seconds)?),
        ],
    )?;
    let Some(listing) = listing else {
        py.clear_exception();
        return Ok(HEAD_UNAVAILABLE.into());
    };
    let listed: Vec<Value> =
        serde_json::from_str(&py.decode(&listing.attr("stdout")?)?).unwrap_or_default();
    let refs = git.method(
        "_run",
        &[
            &repo,
            &py.json(&json!([
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/keeper/pull"
            ]))?,
        ],
    )?;
    let refs = py.decode(&refs.attr("stdout")?)?;
    let records = index
        .method("get", &[&py.text("_log")?])?
        .method("__getitem__", &[&py.int(1)?])?;
    let mut unread = Vec::new();
    for pull in &listed {
        let (Some(number), Some(head)) = (pull["number"].as_u64(), pull["headRefOid"].as_str())
        else {
            continue;
        };
        if records
            .method("__contains__", &[&py.text(head)?])?
            .truth()?
        {
            continue;
        }
        let reference = format!("refs/pull/{number}/head");
        let fetched = format!("refs/keeper/pull/{number}/head ");
        let at = refs
            .lines()
            .find_map(|line| line.strip_prefix(&fetched))
            .unwrap_or("absent");
        unread.push(format!("PR #{number} listed head {head}, {reference} {at}"));
        if unread.len() == NAMED {
            break;
        }
    }
    Ok(if unread.is_empty() {
        HEAD_UNAVAILABLE.into()
    } else {
        format!("{HEAD_UNAVAILABLE}: {}", unread.join("; "))
    })
}
