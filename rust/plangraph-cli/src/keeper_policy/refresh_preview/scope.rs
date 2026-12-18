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
const SCAN_BUDGET: Duration = Duration::from_secs(180);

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
        let deadline = started + SCAN_BUDGET;
        let py = session.py;
        let read = session.refresh.method("_read_candidates", &[])?;
        let scan = read.tuple_at(1)?;
        let candidates: Vec<(String, String)> = read.tuple_at(0)?.decode_json()?;
        let active_keys: BTreeSet<String> = candidates.iter().map(|(key, _)| key.clone()).collect();
        let git = scan.method("_adapter", &[&py.text("git")?])?;
        let registered: BTreeSet<String> = git.method("scan_projects", &[])?.decode_json()?;
        let fetch = scan.attr("_refresh_merged_default_ref")?;
        let fetched = py.dict()?;
        let mut pins = BTreeMap::new();
        let mut cached = BTreeSet::new();
        let mut fetch_time = Duration::ZERO;
        let mut keys = BTreeSet::new();
        for project in order_projects(options.cursors.keys().cloned().collect()) {
            if !registered.contains(&project) {
                return Err(format!(
                    "merge scope repository {project} is absent from the Keeper scan"
                ));
            }
            let name = py.text(&project)?;
            let repo = PathBuf::from(py.decode(&git.method("repo_path", &[&name])?)?);
            let reference = py.decode(&git.method("repo_ref", &[&name])?)?;
            let identity = (repo.clone(), reference.clone());
            if cached.insert(identity) {
                let fetch_started = Instant::now();
                let remaining = deadline.saturating_duration_since(fetch_started);
                let budget = py
                    .module("plangraph.keeper.timing")?
                    .method("io_budget", &[&py.int(remaining.as_secs() as _)?])?;
                budget.method("__enter__", &[])?;
                let result = fetch.call(&[&git, &name], &[]);
                budget.method("__exit__", &[&session.none, &session.none, &session.none])?;
                if !result?.truth()? {
                    return Err(format!(
                        "merge scope default ref refresh failed for {project}"
                    ));
                }
                fetch_time += fetch_started.elapsed();
            }
            let yes = py.module("builtins")?.attr("True")?;
            fetched.method("__setitem__", &[&name, &yes])?;
            let mut unresolved = options.retry_keys.clone();
            if let Some(saved) = ledger.and_then(|state| state.repositories().get(&project)) {
                unresolved.extend(saved.unresolved.iter().cloned());
            }
            let request = merge_scope::Request {
                repo: repo.clone(),
                reference: reference.clone(),
                cursor: options.cursors[&project].clone(),
                active_keys: active_keys.clone(),
                unresolved,
            };
            let scope = request.plan(deadline)?;
            keys.extend(scope.keys.iter().cloned());
            pins.insert(project, (repo, reference, scope));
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

    /// Require each selected history to match the default tip the finished builder indexed.
    pub(super) fn verify(&self, session: &Session<'_>) -> Result<()> {
        let py = session.py;
        let bundle = session.refresh.attr("_bundle")?;
        let warmed = bundle.method("get", &[&py.text("_warmed")?])?;
        for (project, (repo, reference, scope)) in &self.pins {
            let index = warmed.method("get", &[&py.text(project)?])?;
            if !index.truth()?
                || py.decode(&index.method("get", &[&py.text("target")?])?)? != scope.tip
                || merge_scope::pin(repo, reference, Instant::now() + Duration::from_secs(5))?
                    != scope.tip
            {
                return Err(format!(
                    "merge scope tip for {project} differs from the completed index"
                ));
            }
        }
        Ok(())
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

    /// Read only the selected active keys in this committed preview transaction.
    pub(super) fn bind_page<'py>(
        &self,
        session: &Session<'py>,
        view: &Object<'py>,
        project: &Object<'py>,
        after: &Object<'py>,
    ) -> Result<()> {
        let py = session.py;
        let selected_project = py.decode(project)?;
        let after: Option<String> = after.decode_json()?;
        let lower = after.as_ref().map_or(Unbounded, Excluded);
        let states = view.attr("AUTO_STATES")?;
        let rows = py.module("builtins")?.method("list", &[])?;
        let mut count = 0;
        for key in self.keys.range::<String, _>((lower, Unbounded)) {
            let row = view.method("_item", &[&py.text(key)?])?;
            if row.truth()? && eligible(py, &row, &states, &selected_project)? {
                rows.method("append", &[&row])?;
                count += 1;
                if count > PAGE_SIZE {
                    break;
                }
            }
        }
        view.set("_auto_merge_candidates", &py.select_page(&rows)?)
    }
}

fn eligible<'py>(
    py: &'py super::Python,
    row: &Object<'py>,
    states: &Object<'py>,
    project: &str,
) -> Result<bool> {
    let field = |name| row.method("__getitem__", &[&py.text(name)?]);
    let kind = py.decode(&field("kind")?)?;
    let state = field("state")?;
    let selected = py.decode(&field("project")?)?;
    Ok(selected == project
        && !matches!(kind.as_str(), "goal" | "operator_task")
        && states.method("__contains__", &[&state])?.truth()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keeper_policy::refresh_preview::{shared_library, Python};

    #[test]
    fn scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch() {
        let command = crate::test_python::command();
        let interpreter = PathBuf::from(command.get_program());
        let py = Python::new(&shared_library(&interpreter).unwrap(), &interpreter).unwrap();
        let builtins = py.module("builtins").unwrap();
        let none = builtins.attr("None").unwrap();
        let yes = builtins.attr("True").unwrap();
        let no = builtins.attr("False").unwrap();
        let namespace = py.module("types").unwrap().attr("SimpleNamespace").unwrap();
        let session = Session {
            py: &py,
            server: namespace.call(&[], &[]).unwrap(),
            refresh: namespace.call(&[], &[]).unwrap(),
            none,
            no,
        };
        let view = namespace.call(&[], &[]).unwrap();
        let mut scope = Selection {
            keys: (0..28).map(|n| format!("demo:{n:02}")).collect(),
            pins: BTreeMap::new(),
            candidate_ms: 0,
            fetch_ms: 0,
        };
        let rows = py.dict().unwrap();
        let json_module = py.module("json").unwrap();
        for key in scope
            .keys
            .iter()
            .chain(["demo:UNRELATED".to_owned()].iter())
        {
            let mut row = json!({"key": key, "kind": "lane", "project": "demo", "state": "open"});
            if key == "demo:27" {
                row["state"] = json!("done");
            }
            let row = json_module
                .method("loads", &[&py.text(&row.to_string()).unwrap()])
                .unwrap();
            rows.method("__setitem__", &[&py.text(key).unwrap(), &row])
                .unwrap();
        }
        scope.keys.insert("demo:DELETED".into());
        view.set("_item", &rows.attr("get").unwrap()).unwrap();
        view.set(
            "AUTO_STATES",
            &json_module
                .method("loads", &[&py.text("[\"open\"]").unwrap()])
                .unwrap(),
        )
        .unwrap();
        let project = py.text("demo").unwrap();
        let get = |after| {
            scope.bind_page(&session, &view, &project, after).unwrap();
            let page = view
                .method(
                    "_auto_merge_candidates",
                    &[&project, after, &py.int(25).unwrap()],
                )
                .unwrap();
            page.decode_json::<Vec<serde_json::Value>>().unwrap()
        };
        assert_eq!(get(&session.none).len(), PAGE_SIZE + 1);
        let remaining = get(&py.text("demo:24").unwrap());
        assert_eq!(
            remaining
                .iter()
                .map(|row| row["key"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["demo:25", "demo:26"]
        );

        let observed = py.dict().unwrap();
        observed.method("__setitem__", &[&project, &yes]).unwrap();
        let fallback = py.select_page(&session.no).unwrap();
        let callback = py.cached_fetch(&fallback, &observed).unwrap();
        assert!(callback
            .call(&[&session.none, &project], &[])
            .unwrap()
            .truth()
            .unwrap());
        assert!(!callback
            .call(&[&session.none, &py.text("peer").unwrap()], &[])
            .unwrap()
            .truth()
            .unwrap());

        let sha = py.text("commit").unwrap();
        let reference = py.text("origin/main").unwrap();
        let identity = py.arguments(&[&project, &sha, &reference]).unwrap();
        observed.method("__setitem__", &[&identity, &yes]).unwrap();
        let callback = py.batch_lookup(&fallback, &observed).unwrap();
        assert!(callback
            .call(&[&project, &sha, &reference], &[])
            .unwrap()
            .truth()
            .unwrap());
        assert!(!callback
            .call(&[&project, &sha, &py.text("origin/other").unwrap()], &[])
            .unwrap()
            .truth()
            .unwrap());

        let scan = namespace.call(&[], &[]).unwrap();
        scan.set("_warm_merge_candidates", &fallback).unwrap();
        let empty = builtins.method("list", &[]).unwrap();
        let snapshot = py.snapshot(&[&empty, &scan]).unwrap();
        let batch = py
            .batch_snapshot(&snapshot)
            .unwrap()
            .call(&[], &[])
            .unwrap();
        let warm = batch
            .tuple_at(1)
            .unwrap()
            .attr("_warm_merge_candidates")
            .unwrap();
        assert!(!warm
            .call(
                &[&session.none, &project, &session.none, &empty, &observed],
                &[]
            )
            .unwrap()
            .truth()
            .unwrap());
    }
}
