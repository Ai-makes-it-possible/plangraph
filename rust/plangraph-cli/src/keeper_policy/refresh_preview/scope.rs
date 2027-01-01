//! Bind the read-only preview to a Git scope without changing Keeper's close policy.
use super::refusals::{fingerprint, Memory};
use super::{Ledger, Object, Options, Result, Session};
use crate::keeper_policy::{merge_refresh::order_projects, merge_scope};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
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
    /// Refusals a scheduled pass skips while the evidence under them is unchanged.
    memory: RefCell<Memory>,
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
            memory: RefCell::default(),
        })
    }

    /// Skip the remembered refusals whose evidence is unchanged.
    pub(super) fn use_memory(&mut self, memory: Memory) {
        *self.memory.get_mut() = memory;
    }

    /// Hand the memory back to the pass that settles it.
    pub(super) fn take_memory(&self) -> Memory {
        self.memory.take()
    }

    /// True when the row's refusal is remembered and nothing it rests on changed.
    fn skips<'py>(
        &self,
        py: &'py super::Python,
        view: &Object<'py>,
        row: &Object<'py>,
    ) -> Result<bool> {
        let mut memory = self.memory.borrow_mut();
        if !memory.active() {
            return Ok(false);
        }
        let Ok(value) = row.decode_json::<Value>() else {
            return Ok(false);
        };
        let Some(key) = value["key"].as_str() else {
            return Ok(false);
        };
        let mut dependencies = Vec::new();
        for dependency in value["depends_on"].as_array().into_iter().flatten() {
            let Some(name) = dependency.as_str() else {
                return Ok(false);
            };
            let state = match view
                .method("_item", &[&py.text(name)?])?
                .decode_json::<Value>()
            {
                Ok(other) => other["state"].as_str().unwrap_or("").to_owned(),
                Err(_) => return Ok(false),
            };
            dependencies.push((name.to_owned(), state));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        Ok(memory
            .check(key, fingerprint(&value, &dependencies), now)
            .is_some())
    }

    /// Report the seed of each newly evaluated repository before advancing its cursor.
    pub(super) fn seeded_from(&self, ledger: &Ledger) -> BTreeMap<String, String> {
        self.pins
            .iter()
            .filter(|(project, _)| !ledger.repositories().contains_key(*project))
            .map(|(project, (_, _, scope))| (project.clone(), scope.cursor.clone()))
            .collect()
    }

    /// Keep the repositories whose completed index is still their default tip, and name those
    /// whose branch moved on. A moved repository is evaluated again by the next pass.
    pub(super) fn retain_ready(&mut self, session: &Session<'_>) -> Result<Vec<String>> {
        if self.pins.is_empty() {
            return Ok(Vec::new());
        }
        let (ready, moved) = self.ready_projects(session)?;
        self.pins.retain(|project, _| ready.contains(project));
        if self.pins.is_empty() && moved.is_empty() {
            return Err("no scoped repositories finished with a verified tip".into());
        }
        self.keys = self
            .pins
            .values()
            .flat_map(|(_, _, scope)| scope.keys.iter().cloned())
            .collect();
        Ok(moved)
    }

    /// Split the pins into those that match their index and default tip and those that moved.
    fn ready_projects(&self, session: &Session<'_>) -> Result<(BTreeSet<String>, Vec<String>)> {
        let py = session.py;
        let bundle = session.refresh.attr("_bundle")?;
        let warmed = bundle.method("get", &[&py.text("_warmed")?])?;
        let (mut ready, mut moved) = (BTreeSet::new(), Vec::new());
        for (project, (repo, reference, scope)) in &self.pins {
            let index = warmed.method("get", &[&py.text(project)?])?;
            let target = if index.truth()? {
                index
                    .method("get", &[&py.text("target")?])?
                    .decode_json::<Option<String>>()?
            } else {
                None
            };
            let tip = target.as_ref().and_then(|_| {
                py.native(|| {
                    merge_scope::pin(repo, reference, Instant::now() + Duration::from_secs(5))
                })
                .ok()
            });
            match (target, tip) {
                (Some(target), Some(tip)) if target == scope.tip && tip == scope.tip => {
                    ready.insert(project.clone());
                }
                (Some(_), Some(_)) => {
                    eprintln!("merge scope {project}: its branch moved; the next pass takes it");
                    moved.push(project.clone());
                }
                _ => eprintln!("merge scope candidate index or tip unavailable for {project}"),
            }
        }
        Ok((ready, moved))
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
    /// A repository that is new to the ledger drops a key only when this pass looked at it: a key
    /// the portion did not reach stays owed. Returns every key the settled ledger keeps open.
    pub(super) fn settle_applied(
        self,
        ledger: &Ledger,
        path: &Path,
        closed: &BTreeSet<String>,
        pending: &BTreeSet<String>,
        bootstrap: bool,
        looked_at: impl Fn(&str) -> bool,
    ) -> Result<BTreeSet<String>> {
        let mut pins = self.pins;
        for (project, (_, _, scope)) in &mut pins {
            let initializing = bootstrap && !ledger.repositories().contains_key(project);
            scope
                .keys
                .retain(|key| stays_open(key, closed, pending, initializing, &looked_at));
        }
        ledger.commit(
            path,
            pins.iter()
                .map(|(project, (_, _, scope))| (project.as_str(), scope)),
        )?;
        // Whatever repository a key belongs to, and whichever portion left it open.
        Ok(Ledger::read(path)?
            .repositories()
            .values()
            .flat_map(|cursor| cursor.unresolved.iter().cloned())
            .collect())
    }

    /// The selected keys that sort after `after` and so have not had their turn yet.
    pub(super) fn keys_after(&self, after: &str) -> Vec<String> {
        self.keys
            .range::<str, _>((Excluded(after), Unbounded))
            .cloned()
            .collect()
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
                if self.skips(py, view, &row)? {
                    continue;
                }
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

#[path = "scope/full.rs"]
mod full;
pub(super) use full::settle_full;

#[cfg(test)]
pub(super) mod tests;

/// Whether a key of a repository stays unresolved in the ledger after a pass. A repository that is
/// new to the ledger drops the keys the pass looked at and did not refuse; a key the pass did not
/// reach is never dropped, so a later portion still owes it.
fn stays_open(
    key: &str,
    closed: &BTreeSet<String>,
    pending: &BTreeSet<String>,
    initializing: bool,
    looked_at: &impl Fn(&str) -> bool,
) -> bool {
    !closed.contains(key) && (!initializing || pending.contains(key) || !looked_at(key))
}

#[cfg(test)]
mod settlement_tests {
    use super::*;

    /// A repository that first appears in a resumed portion keeps the keys outside the portion's
    /// range: the portion never looked at them.
    #[test]
    fn a_new_repository_keeps_the_keys_the_portion_did_not_reach() {
        let set = |keys: &[&str]| {
            keys.iter()
                .map(|key| (*key).to_owned())
                .collect::<BTreeSet<_>>()
        };
        let (closed, pending) = (set(&["b:CLOSED"]), set(&["b:REFUSED"]));
        let looked_at = |key: &str| key > "b:M" && key <= "b:S";
        let open =
            |key: &str, initializing| stays_open(key, &closed, &pending, initializing, &looked_at);
        // Before the start and after the end: not looked at, kept.
        assert!(open("b:EARLY", true) && open("b:TAIL", true));
        // Looked at and not refused: the first scan's baseline drops it.
        assert!(!open("b:N", true));
        // Refused in the range: kept. Closed: dropped wherever it lies.
        assert!(open("b:REFUSED", true));
        assert!(!open("b:CLOSED", true) && !open("b:CLOSED", false));
        // A repository the ledger already knows keeps everything not closed.
        assert!(open("b:N", false));
    }
}
