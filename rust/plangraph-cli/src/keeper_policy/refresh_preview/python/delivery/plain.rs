//! Opt a peer's trailed plain merges into frozen automatic close.
use super::{classify::Delivery, Object, Python, Result};
use crate::keeper_policy::{deploy_snapshot::Commit, refresh_observations::item_id};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const PROJECTS: &str = "_plain_merge_landing_projects";

#[derive(Deserialize, Serialize)]
pub(super) struct PlainLanding {
    head: String,
    date: String,
    names: Vec<String>,
}

impl PlainLanding {
    /// Keep the pinned second parent and own trailers of a two-parent merge without a PR.
    pub(super) fn from_commit(
        row: &(Vec<String>, Option<Commit>),
        names: &[String],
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
        })
    }

    /// Match only a trailer from this merge commit, using Keeper's key spellings.
    fn names(&self, key: &str) -> bool {
        item_id(key).is_some_and(|bare| self.names.iter().any(|name| name == key || name == bare))
    }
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
            .filter_map(|(project, settings)| {
                (project != "plangraph"
                    && settings["allow_plain_merge_landing"].as_bool() == Some(true))
                .then_some(project)
            })
            .collect::<Vec<_>>();
        store.set(PROJECTS, &self.json(&names)?)
    }
}

/// Check the resolved repository's configured opt-in.
pub(super) fn enabled(py: &Python, store: &Object<'_>, project: &Object<'_>) -> Result<bool> {
    let selected = store.attr("__dict__")?.method(
        "get",
        &[&py.text(PROJECTS)?, &py.json(&Vec::<String>::new())?],
    )?;
    selected.method("__contains__", &[project])?.truth()
}

/// Keep the established proof builder for everything but verified plain merges.
pub(super) fn proofs<'py>(
    py: &'py Python,
    original: &Object<'py>,
    store: &Object<'py>,
    item: &Object<'py>,
    project: &Object<'py>,
    classes: &Object<'py>,
    key: &str,
) -> Result<Option<Object<'py>>> {
    let Some(work) = store
        .attr("_merged_work_commits")?
        .call_preserving_error(&[item], || Ok(()))?
    else {
        return Ok(None);
    };
    let commits: Vec<Value> = work.decode_json()?;
    let mut plain = BTreeMap::new();
    let mut remaining = Vec::new();
    for commit in commits {
        let sha = commit["merge"]["sha"]
            .as_str()
            .or_else(|| commit["sha"].as_str());
        if let Some((sha, landing)) =
            qualifying_landing(py, store, item, project, classes, &commit, sha, key)?
        {
            plain.insert(
                sha.to_owned(),
                json!({
                    "pr": null, "decision_id": null, "merge_sha": sha,
                    "head": landing.head, "merged_at": landing.date, "plain_merge": true
                }),
            );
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
    normal.extend(plain.into_values());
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
        .filter(|landing| landing.names(key))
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
