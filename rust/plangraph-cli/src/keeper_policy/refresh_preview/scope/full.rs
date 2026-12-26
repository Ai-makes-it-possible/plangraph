//! Settle the cursors of a full rebuild.
use super::super::{Ledger, Object, Result, Session};
use crate::keeper_policy::merge_scope;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Seed or repair cursors from the actual repos a full completed pass has pinned, and name
/// those whose branch moved on: their cursor waits for the next pass.
pub(in crate::keeper_policy::refresh_preview) fn settle_full(
    session: &Session<'_>,
    bundle: &Object<'_>,
    ledger: &Ledger,
    path: &Path,
    pending: &BTreeSet<String>,
    proven_pending: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let py = session.py;
    let git = session
        .server
        .attr("store")?
        .method("_adapter", &[&py.text("git")?])?;
    let warmed = bundle.method("get", &[&py.text("_warmed")?])?;
    let projects: Vec<String> = py
        .module("builtins")?
        .method("list", &[&warmed.method("keys", &[])?])?
        .decode_json()?;
    let mut scopes = std::collections::BTreeMap::new();
    let mut attributed = BTreeSet::new();
    let mut moved = Vec::new();
    for project in projects {
        let name = py.text(&project)?;
        let index = warmed.method("get", &[&name])?;
        let tip: Option<String> = index.method("get", &[&py.text("target")?])?.decode_json()?;
        let Some(tip) = tip else { continue };
        let repository = PathBuf::from(py.decode(&git.method("repo_path", &[&name])?)?);
        let reference = py.decode(&git.method("repo_ref", &[&name])?)?;
        let current = py.native(|| {
            merge_scope::pin(
                &repository,
                &reference,
                Instant::now() + Duration::from_secs(5),
            )
        })?;
        if current != tip {
            eprintln!("merge scope {project}: its branch moved; the next pass takes it");
            moved.push(project);
            continue;
        }
        let before = ledger
            .repositories()
            .get(&project)
            .map_or(tip.as_str(), |cursor| &cursor.tip);
        let commits = index.method("get", &[&py.text("commits")?])?;
        let names: BTreeSet<String> = py
            .module("builtins")?
            .method("list", &[&commits.method("keys", &[])?])?
            .decode_json()?;
        let already_pending = ledger.repositories().get(&project);
        let unresolved: BTreeSet<_> = pending
            .iter()
            .filter(|key| {
                let bare = key.split_once(':').map_or(key.as_str(), |(_, bare)| bare);
                names.contains(*key)
                    || names.contains(bare)
                    || proven_pending.contains(*key)
                    || already_pending.is_some_and(|repo| repo.unresolved.contains(*key))
            })
            .cloned()
            .collect();
        attributed.extend(unresolved.iter().cloned());
        scopes.insert(
            project,
            merge_scope::Scope {
                cursor: before.to_owned(),
                tip,
                keys: unresolved,
            },
        );
    }
    if scopes.is_empty() {
        if !moved.is_empty() {
            return Ok(moved);
        }
        return Err("full merge refresh has no verified repository tips".into());
    }
    // Revision hints and refusals before repository resolution need not
    // appear in any trailer index. Keep them available to the next scoped
    // pass even if only a subset of the warmed repositories is then ready.
    let unattributed = pending.difference(&attributed).cloned();
    for scope in scopes.values_mut() {
        scope.keys.extend(unattributed.clone());
    }
    ledger.commit(
        path,
        scopes
            .iter()
            .map(|(project, scope)| (project.as_str(), scope)),
    )?;
    Ok(moved)
}
