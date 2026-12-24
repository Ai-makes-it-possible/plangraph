//! Opt a peer's trailed plain merges into frozen automatic close.
use super::{classify::Delivery, Object, Python, Result};
use crate::keeper_policy::{
    deploy_snapshot::{Commit, History},
    refresh_observations::item_id,
    refresh_preview::claim_landings::names_item,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const PROJECTS: &str = "_plain_merge_landing_projects";

#[derive(Deserialize, Serialize)]
pub(super) struct PlainLanding {
    head: String,
    date: String,
    names: Vec<String>,
    early: BTreeSet<String>,
}

impl PlainLanding {
    /// Keep the pinned second parent and own trailers of a two-parent merge without a PR.
    pub(super) fn from_commit(
        row: &(Vec<String>, Option<Commit>),
        names: &[String],
        early: BTreeSet<String>,
    ) -> Option<Self> {
        let [_, head] = row.0.as_slice() else {
            return None;
        };
        let commit = row.1.as_ref()?;
        if commit.merge.is_some() {
            return None;
        }
        Some(Self {
            head: head.clone(),
            date: commit.date.clone()?,
            names: names.to_vec(),
            early,
        })
    }

    /// Match this merge's own trailer, or that of a commit below a merge before the fixed commit.
    fn names(&self, key: &str, local: bool) -> bool {
        item_id(key).is_some_and(|bare| self.names.iter().any(|name| name == key || name == bare))
            || names_item(self.early.iter(), key, local)
    }
}

/// The pinned main commits up to and including `fixed`.
pub(super) fn ancestors<'a>(history: &'a History, fixed: &str) -> HashSet<&'a str> {
    let mut seen = HashSet::new();
    let mut pending: Vec<_> = history.get_key_value(fixed).into_iter().collect();
    while let Some((sha, row)) = pending.pop() {
        if seen.insert(sha.as_str()) {
            pending.extend(
                row.0
                    .iter()
                    .filter_map(|parent| history.get_key_value(parent)),
            );
        }
    }
    seen
}

/// Read the fixed commit; a value that is no full commit ID on main cannot be used.
pub(super) fn fixed_commit(
    setting: &Value,
    history: &History,
) -> std::result::Result<Option<String>, ()> {
    if setting.is_null() {
        return Ok(None);
    }
    setting
        .as_str()
        .map(str::to_ascii_lowercase)
        .filter(|sha| history.contains_key(sha))
        .map(Some)
        .ok_or(())
}

/// Say in the item's refusal that an unusable fixed commit leaves the setting off.
pub(super) fn name_unusable_setting(py: &Python) -> Result<()> {
    let (kind, error, _) = py.take_exception()?;
    let refused = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    if kind.value == refused.value && py.decode(&error.attr("msg")?)? == "merged_pr_missing" {
        super::refused(
            py,
            "evidence_unverified",
            "merged_pr_missing: plain_merge_landing_until is not a commit on main, so it is off",
        )?;
    } else {
        unsafe { (py.0.set_exception)(kind.value, error.value) };
    }
    Ok(())
}

impl Python {
    /// Bind the router-owned repo flags from the raw config shared by the daemon and preview.
    pub(in crate::keeper_policy::refresh_preview) fn bind_plain_merge_projects(
        &self,
        store: &Object<'_>,
        config: &Value,
    ) -> Result<()> {
        let names = config["repos"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(project, settings)| {
                *project != "plangraph"
                    && settings["allow_plain_merge_landing"].as_bool() == Some(true)
            })
            .map(|(project, settings)| {
                (
                    project.clone(),
                    settings["plain_merge_landing_until"].clone(),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        store.set(PROJECTS, &self.json(&names)?)
    }
}

/// The resolved repository's opt-in: its `plain_merge_landing_until` value, or `None` when off.
pub(super) fn enabled(
    py: &Python,
    store: &Object<'_>,
    project: &Object<'_>,
) -> Result<Option<Value>> {
    let selected = store
        .attr("__dict__")?
        .method("get", &[&py.text(PROJECTS)?, &py.dict()?])?;
    if !selected.method("__contains__", &[project])?.truth()? {
        return Ok(None);
    }
    selected
        .method("__getitem__", &[project])?
        .decode_json()
        .map(Some)
}

/// Keep the established proof builder for everything but verified plain merges.
pub(super) fn proofs<'py>(
    py: &'py Python,
    original: &Object<'py>,
    store: &Object<'py>,
    item: &Object<'py>,
    project: &Object<'py>,
    classes: &Object<'py>,
    (key, local): (&str, bool),
) -> Result<Option<Object<'py>>> {
    let Some(work) = store
        .attr("_merged_work_commits")?
        .call_preserving_error(&[item], || Ok(()))?
    else {
        return Ok(None);
    };
    let commits: Vec<Value> = work.decode_json()?;
    let mut plain = Vec::<Value>::new();
    let mut remaining = Vec::new();
    // Where each landing stands among the work commits, newest first.
    let mut order = BTreeMap::new();
    let mut landed = BTreeSet::new();
    for (place, commit) in commits.into_iter().enumerate() {
        let sha = commit["merge"]["sha"]
            .as_str()
            .or_else(|| commit["sha"].as_str());
        if let Some(sha) = sha {
            order.entry(sha.to_owned()).or_insert(place);
        }
        if let Some((sha, landing)) =
            qualifying_landing(py, store, item, project, classes, &commit, sha, key, local)?
        {
            if landed.insert(sha.to_owned()) {
                plain.push(json!({
                    "pr": null, "decision_id": null, "merge_sha": sha,
                    "head": landing.head, "merged_at": landing.date, "plain_merge": true
                }));
            }
        } else {
            remaining.push(commit);
        }
    }
    if plain.is_empty() {
        return original.call_preserving_error(&[store, item], || Ok(()));
    }
    let mut normal = Vec::<Value>::new();
    if !remaining.is_empty() {
        let view = py.module("copy")?.method("copy", &[store])?;
        let visible = py.json(&remaining)?;
        view.set(
            "_merged_work_commits",
            &py.scoped_callable(&super::super::CONSTANT, &visible)?,
        )?;
        let Some(proofs) = original.call_preserving_error(&[&view, item], || Ok(()))? else {
            return Ok(None);
        };
        normal = proofs.decode_json()?;
    }
    normal.extend(plain);
    // The first proof is recorded as the item's head, whichever way the newest work landed.
    normal.sort_by_key(|proof| {
        proof["merge_sha"]
            .as_str()
            .and_then(|sha| order.get(sha))
            .copied()
    });
    py.json(&normal).map(Some)
}

/// Preserve any available forge or lane decision proof for a plain-looking merge.
#[allow(clippy::too_many_arguments)]
fn qualifying_landing<'a>(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    project: &Object<'_>,
    classes: &Object<'_>,
    commit: &Value,
    sha: Option<&'a str>,
    key: &str,
    local: bool,
) -> Result<Option<(&'a str, PlainLanding)>> {
    let Some(sha) = sha else {
        return Ok(None);
    };
    let sha_arg = py.text(sha)?;
    let delivery = classes
        .method("get", &[&sha_arg])?
        .decode_json::<Option<Delivery>>()?;
    let Some(landing) = delivery
        .and_then(|delivery| delivery.plain)
        .filter(|landing| landing.names(key, local))
    else {
        return Ok(None);
    };
    if store
        .method("_landing_for", &[project, &sha_arg])?
        .truth()?
    {
        return Ok(None);
    }
    if let Some(subject) = commit["merge"]["subject"].as_str() {
        if store
            .method(
                "_lane_merge_decision",
                &[item, &py.text(subject)?, &sha_arg],
            )?
            .truth()?
        {
            return Ok(None);
        }
    }
    Ok(Some((sha, landing)))
}
