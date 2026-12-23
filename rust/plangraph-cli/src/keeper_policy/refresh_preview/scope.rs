//! Bind the read-only preview to a Git scope without changing Keeper's close policy.
use super::{Ledger, Object, Options, Result, Session};
use crate::keeper_policy::{merge_refresh::order_projects, merge_scope};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Bound::{Excluded, Unbounded},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) const PAGE_SIZE: usize = 25;
/// Select a cursor page or one exact named row in the committed view.
pub(super) enum Page<'a> {
    Cursor(&'a Selection),
    Named(&'a super::NamedPage<'a>),
}
const SCOPE_BUDGET: Duration = Duration::from_secs(65);

pub(super) struct Selection {
    keys: BTreeSet<String>,
    pins: BTreeMap<String, (PathBuf, String, merge_scope::Scope)>,
    pub(super) candidate_ms: u64,
    pub(super) fetch_ms: u64,
}

impl Selection {
    /// Take the original committed snapshot and retain only the requested deliveries and retries.
    pub(super) fn prepare(
        session: &Session<'_>,
        options: &Options,
        ledger: Option<&Ledger>,
    ) -> Result<Self> {
        let started = Instant::now();
        let deadline = started + SCOPE_BUDGET;
        let py = session.py;
        let read = session.refresh.method("_read_candidates", &[])?;
        let scan = read.tuple_at(1)?;
        let candidates: Vec<(String, String)> = read.tuple_at(0)?.decode_json()?;
        let active_keys: BTreeSet<String> = candidates.iter().map(|(key, _)| key.clone()).collect();
        let git = scan.method("_adapter", &[&py.text("git")?])?;
        let registered = order_projects(git.method("scan_projects", &[])?.decode_json()?);
        let fetch = scan.attr("_refresh_merged_default_ref")?;
        let fetch_started = Instant::now();
        let fetched = super::scan::refresh_defaults(py, &scan, &git, &registered)?;
        let fetch_time = fetch_started.elapsed();
        let mut pins = BTreeMap::new();
        let mut keys = BTreeSet::new();
        let projects = if options.bootstrap {
            registered.clone()
        } else {
            order_projects(options.cursors.keys().cloned().collect())
        };
        let recorded = if options.bootstrap
            && projects
                .iter()
                .any(|project| !options.cursors.contains_key(project))
        {
            super::seed::recorded_merges(session).unwrap_or_else(|error| {
                eprintln!(
                    "merge scope Keeper evidence unavailable: {}",
                    pg_worker_core::redact::redact(&error)
                );
                BTreeSet::new()
            })
        } else {
            BTreeSet::new()
        };
        for project in projects {
            if !registered.contains(&project) {
                eprintln!("merge scope repository {project} is absent from the Keeper scan");
                continue;
            }
            let name = py.text(&project)?;
            if !fetched.method("__getitem__", &[&name])?.truth()? {
                eprintln!("merge scope default ref refresh failed for {project}");
                continue;
            }
            let planned = (|| {
                let repo = PathBuf::from(py.decode(&git.method("repo_path", &[&name])?)?);
                let reference = py.decode(&git.method("repo_ref", &[&name])?)?;
                let mut unresolved = options.retry_keys.clone();
                if let Some(saved) = ledger.and_then(|state| state.repositories().get(&project)) {
                    unresolved.extend(saved.unresolved.iter().cloned());
                }
                let scope = py.native(|| {
                    let cursor = if let Some(cursor) = options.cursors.get(&project) {
                        cursor.clone()
                    } else {
                        // Before the first ledger, older unresolved deliveries can predate the seed.
                        unresolved.extend(active_keys.iter().cloned());
                        let tip = merge_scope::pin(&repo, &reference, deadline)?;
                        merge_scope::bootstrap_cursor(&repo, &tip, &recorded, deadline)?
                    };
                    merge_scope::Request {
                        repo: repo.clone(),
                        reference: reference.clone(),
                        cursor,
                        active_keys: active_keys.clone(),
                        unresolved,
                    }
                    .plan(deadline)
                })?;
                Ok::<_, String>((repo, reference, scope))
            })();
            let (repo, reference, scope) = match planned {
                Ok(planned) => planned,
                Err(error) => {
                    eprintln!("merge scope {project}: {error}");
                    // Its freshly fetched index still participates in cross-repo ambiguity checks.
                    continue;
                }
            };
            keys.extend(scope.keys.iter().cloned());
            pins.insert(project, (repo, reference, scope));
        }
        if pins.is_empty() {
            return Err("merge scope could not verify any configured repository cursor".into());
        }
        scan.set(
            "_refresh_merged_default_ref",
            &py.cached_fetch(&fetch, &fetched)?,
        )?;
        let inputs = scan.attr("_deploy_inputs")?;
        let filtered_inputs = py.dict()?;
        for key in &keys {
            let key = py.text(key)?;
            let row = inputs.method("__getitem__", &[&key])?;
            filtered_inputs.method("__setitem__", &[&key, &row])?;
        }
        scan.set("_deploy_inputs", &filtered_inputs)?;
        let candidates: Vec<_> = candidates
            .into_iter()
            .filter(|(key, _)| keys.contains(key))
            .collect();
        let candidates = py
            .module("json")?
            .method("loads", &[&py.text(&json!(candidates).to_string())?])?;
        session
            .refresh
            .set("_read_candidates", &py.snapshot(&[&candidates, &scan])?)?;
        Ok(Self {
            keys,
            pins,
            candidate_ms: started.elapsed().saturating_sub(fetch_time).as_millis() as u64,
            fetch_ms: fetch_time.as_millis() as u64,
        })
    }

    /// Report the seed of each newly evaluated repository before advancing its cursor.
    pub(super) fn seeded_from(&self, ledger: &Ledger) -> BTreeMap<String, String> {
        self.pins
            .iter()
            .filter(|(project, _)| !ledger.repositories().contains_key(*project))
            .map(|(project, (_, _, scope))| (project.clone(), scope.cursor.clone()))
            .collect()
    }

    /// Require each selected history to match the default tip the finished builder indexed.
    pub(super) fn verify(&self, session: &Session<'_>) -> Result<()> {
        let valid = self.ready_projects(session)?;
        if let Some(project) = self.pins.keys().find(|project| !valid.contains(*project)) {
            return Err(format!(
                "merge scope tip for {project} differs from the completed index"
            ));
        }
        Ok(())
    }

    /// Keep independent repos eligible after a peer could not finish indexing.
    pub(super) fn retain_ready(&mut self, session: &Session<'_>) -> Result<()> {
        let projects = self.ready_projects(session)?;
        self.pins.retain(|project, _| projects.contains(project));
        if self.pins.is_empty() {
            return Err("no scoped repositories finished with a verified tip".into());
        }
        self.keys = self
            .pins
            .values()
            .flat_map(|(_, _, scope)| scope.keys.iter().cloned())
            .collect();
        Ok(())
    }

    fn ready_projects(&self, session: &Session<'_>) -> Result<BTreeSet<String>> {
        let py = session.py;
        let bundle = session.refresh.attr("_bundle")?;
        let warmed = bundle.method("get", &[&py.text("_warmed")?])?;
        let mut ready = BTreeSet::new();
        for (project, (repo, reference, scope)) in &self.pins {
            let index = warmed.method("get", &[&py.text(project)?])?;
            if index.truth()?
                && index
                    .method("get", &[&py.text("target")?])?
                    .decode_json::<Option<String>>()?
                    .as_deref()
                    == Some(&scope.tip)
                && py
                    .native(|| {
                        merge_scope::pin(repo, reference, Instant::now() + Duration::from_secs(5))
                    })
                    .is_ok_and(|tip| tip == scope.tip)
            {
                ready.insert(project.clone());
            } else {
                eprintln!("merge scope candidate index or tip unavailable for {project}");
            }
        }
        Ok(ready)
    }

    /// Announce the verified candidate interval and retained work for every repository.
    pub(super) fn print(&self) {
        for (project, (_, _, scope)) in &self.pins {
            println!(
                "merge_scope {}",
                json!({"project": project, "selection": scope})
            );
        }
    }

    /// A preview has no applied receipts, so all selected active keys remain unresolved.
    pub(super) fn settle(&self, ledger: &Ledger, path: &Path) -> Result<()> {
        ledger.commit(
            path,
            self.pins
                .iter()
                .map(|(project, (_, _, scope))| (project.as_str(), scope)),
        )
    }

    /// Commit only scopes the pass verified and retain keys without a successful close receipt.
    pub(super) fn settle_applied(
        self,
        ledger: &Ledger,
        path: &Path,
        closed: &BTreeSet<String>,
        pending: &BTreeSet<String>,
        bootstrap: bool,
    ) -> Result<()> {
        let mut pins = self.pins;
        for (project, (_, _, scope)) in &mut pins {
            let initializing = bootstrap && !ledger.repositories().contains_key(project);
            scope
                .keys
                .retain(|key| !closed.contains(key) && (!initializing || pending.contains(key)));
        }
        ledger.commit(
            path,
            pins.iter()
                .map(|(project, (_, _, scope))| (project.as_str(), scope)),
        )
    }

    /// Read only the selected active keys in this committed preview transaction.
    pub(super) fn bind_page<'py>(
        &self,
        session: &Session<'py>,
        view: &Object<'py>,
        project: &Object<'py>,
        after: &Object<'py>,
    ) -> Result<()> {
        let py = session.py;
        let selected_project: Option<String> = project.decode_json()?;
        let after: Option<String> = after.decode_json()?;
        let lower = after.as_ref().map_or(Unbounded, Excluded);
        let states = view.attr("AUTO_STATES")?;
        let rows = py.module("builtins")?.method("list", &[])?;
        let mut count = 0;
        for key in self.keys.range::<String, _>((lower, Unbounded)) {
            let row = view.method("_item", &[&py.text(key)?])?;
            if row.truth()? && eligible(py, &row, &states, selected_project.as_deref())? {
                rows.method("append", &[&row])?;
                count += 1;
                if count > PAGE_SIZE {
                    break;
                }
            }
        }
        bind_rows(py, view, &rows)
    }
}

/// Bind a frozen candidate list to the existing Store close loop.
pub(super) fn bind_rows(py: &super::Python, view: &Object<'_>, rows: &Object<'_>) -> Result<()> {
    view.set("_auto_merge_candidates", &py.select_page(rows)?)
}

/// Use the Store's eligible states and lane kinds for both close scopes.
pub(super) fn eligible<'py>(
    py: &'py super::Python,
    row: &Object<'py>,
    states: &Object<'py>,
    project: Option<&str>,
) -> Result<bool> {
    let field = |name| row.method("__getitem__", &[&py.text(name)?]);
    let kind = py.decode(&field("kind")?)?;
    let state = field("state")?;
    let selected = py.decode(&field("project")?)?;
    Ok(project.is_none_or(|project| selected == project)
        && !matches!(kind.as_str(), "goal" | "operator_task")
        && states.method("__contains__", &[&state])?.truth()?)
}

/// Seed or repair cursors from the actual repos a full completed pass has pinned.
pub(super) fn settle_full(
    session: &Session<'_>,
    bundle: &Object<'_>,
    ledger: &Ledger,
    path: &Path,
    pending: &BTreeSet<String>,
    proven_pending: &BTreeSet<String>,
) -> Result<()> {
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
    let mut scopes = BTreeMap::new();
    let mut attributed = BTreeSet::new();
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
            return Err(format!("merge scope full rebuild tip moved for {project}"));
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
    )
}

#[cfg(test)]
pub(super) mod tests;
