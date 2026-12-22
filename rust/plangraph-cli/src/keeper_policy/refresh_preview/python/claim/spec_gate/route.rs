//! `POST /v1/spec_gate`: preflight, refresh reservation, spec-only lease, receipt and counts.
use super::{items, mode, report, tree_for, unlocked, write, DbLedger};
use crate::{
    keeper_policy::project_spec_gate::{
        store::{self, Lane, Ledger, Receipt},
        Tree,
    },
    spec::refresh::repair,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

use super::super::super::{batch::invoke, Object, Python, Raw, Result};

/// One authenticated request against the installed Store.
struct Call<'py> {
    py: &'py Python,
    store: Object<'py>,
    principal: Object<'py>,
    body: Value,
}

/// Roles that may hold a claim or ask about one.
const CLAIMANTS: [&str; 3] = ["l1", "worker", "phase-worker"];

impl Call<'_> {
    fn name(&self) -> Result<String> {
        self.py.decode(&self.principal.attr("name")?)
    }

    fn role(&self) -> Result<String> {
        self.py.decode(&self.principal.attr("role")?)
    }

    fn sees(&self, project: &str) -> Result<bool> {
        let projects: Vec<String> = self.principal.attr("projects")?.decode_json()?;
        Ok(self.role()? == "router" || projects.iter().any(|name| name == project))
    }

    fn require(&self, keys: &[String]) -> Result<()> {
        for key in keys {
            let project = key.split_once(':').map_or("", |(project, _)| project);
            if !self.sees(project)? {
                return Err(format!("forbidden: not scoped to project {project:?}"));
            }
        }
        Ok(())
    }

    fn keys(&self) -> Result<Vec<String>> {
        let keys: Vec<String> = serde_json::from_value(self.body["keys"].clone())
            .map_err(|_| "validation: keys must list item keys")?;
        if keys.is_empty() || keys.len() > 200 {
            return Err("validation: expected 1 to 200 keys".into());
        }
        self.require(&keys)?;
        Ok(keys)
    }

    fn run(&self) -> Result<&str> {
        self.body["run"]
            .as_str()
            .filter(|run| !run.is_empty())
            .ok_or_else(|| "validation: run is required".into())
    }

    fn now(&self) -> Result<f64> {
        self.store.method("now", &[])?.decode_json()
    }

    fn write<T>(&self, work: impl FnOnce(&DbLedger<'_>, f64) -> Result<T>) -> Result<T> {
        let db = DbLedger::new(self.py, &self.store)?;
        let now = self.now()?;
        write(self.py, &self.store, || work(&db, now))
    }

    fn tree(&self, project: &str) -> Result<std::result::Result<Tree, String>> {
        unlocked(self.py, || Ok(tree_for(self.py, &self.store, project)))
    }

    /// Findings for the lanes among `keys`; blocked ones join the refresh-due list.
    fn check(&self) -> Result<Value> {
        let rows = items(&self.store)?;
        let mut answers = Vec::new();
        for key in self.keys()? {
            let Some(item) = rows
                .iter()
                .find(|item| item["key"] == key && item["kind"] == "lane")
            else {
                answers.push(json!({"key":key,"code":null}));
                continue;
            };
            let project = item["project"].as_str().unwrap_or_default();
            let tree = self.tree(project)?;
            let claimed = item["state"] == "claimed";
            let row = self.store.method("_item", &[&self.py.text(&key)?])?;
            let verdict = if claimed {
                let answer = report(self.py, &self.store, &row, &tree)?;
                (
                    answer["code"].as_str().map(str::to_owned),
                    answer["detail"].clone(),
                )
            } else {
                let verdict = self.write(|db, now| {
                    store::check(db, tree.as_ref().map_err(String::as_str), &key, now, true)
                })?;
                (verdict.code.map(str::to_owned), json!(verdict.detail))
            };
            answers.push(json!({"key":key,"mode":mode(project),"code":verdict.0,
                "detail":verdict.1}));
        }
        Ok(json!({"items":answers}))
    }

    fn reserve(&self) -> Result<Value> {
        let keys = self.keys()?;
        let mut entropy = [0u8; 8];
        getrandom::fill(&mut entropy).map_err(|_| "no entropy for a refresh run id")?;
        let run = format!("refresh-{:016x}", u64::from_le_bytes(entropy));
        let reservation = self.write(|db, now| store::reserve(db, &keys, &run, now))?;
        Ok(json!(reservation))
    }

    fn lease(&self) -> Result<Value> {
        let (keys, run, holder) = (self.keys()?, self.run()?, self.name()?);
        let paths = self.write(|db, now| {
            let mut paths = Vec::new();
            for key in &keys {
                paths.extend(
                    store::lease(db, key, &holder, run, now)
                        .map_err(|error| format!("conflict: {error}"))?,
                );
            }
            Ok(paths)
        })?;
        Ok(json!({"run":run,"paths":paths,"purpose":"spec"}))
    }

    fn receipt(&self) -> Result<Value> {
        let receipt: Receipt = serde_json::from_value(self.body["receipt"].clone())
            .map_err(|_| "validation: malformed receipt")?;
        self.require(std::slice::from_ref(&receipt.key))?;
        let project = receipt.key.split_once(':').map_or("", |parts| parts.0);
        let tree = self
            .tree(project)?
            .map_err(|error| format!("spec_gate_unavailable: {error}"))?;
        let holder = self.name()?;
        self.write(|db, now| {
            store::receipt(db, &tree, &receipt, &holder, now)
                .map_err(|error| format!("conflict: {error}"))
        })?;
        Ok(json!({"key":receipt.key,"confirmed":receipt.tip}))
    }

    fn release(&self) -> Result<Value> {
        let run = self.run()?;
        let elapsed = self.body["keys"]
            .as_u64()
            .zip(self.body["elapsed_ms"].as_u64())
            .map(|(keys, elapsed)| (usize::try_from(keys).unwrap_or(0), elapsed));
        self.write(|db, _| store::release(db, run, elapsed))?;
        Ok(json!({"released":run}))
    }

    fn due(&self) -> Result<Value> {
        let db = DbLedger::new(self.py, &self.store)?;
        let mut due = BTreeMap::new();
        for (key, row) in db.list("due")? {
            if self.sees(key.split_once(':').map_or("", |parts| parts.0))? {
                due.insert(key, row);
            }
        }
        Ok(json!({"due":due}))
    }

    /// The three numbers of the stop rule per visible project.
    fn counts(&self) -> Result<Value> {
        let none = self.py.module("builtins")?.attr("None")?;
        let groups: Value = self
            .store
            .attr("_ready_groups")?
            .call(&[], &[("n", &none)])?
            .decode_json()?;
        let rows = items(&self.store)?;
        let ready = groups["items"].as_array().into_iter().flatten();
        let live = rows.iter().filter(|item| item["state"] == "claimed");
        let mut lanes = Vec::new();
        for (item, live) in ready
            .map(|item| (item, false))
            .chain(live.map(|item| (item, true)))
        {
            let (Some(key), Some(project)) = (item["key"].as_str(), item["project"].as_str())
            else {
                continue;
            };
            if item["kind"] == "lane" && self.sees(project)? {
                lanes.push(Lane { key, project, live });
            }
        }
        let db = DbLedger::new(self.py, &self.store)?;
        let now = self.now()?;
        let tree_of = |project: &str| tree_for(self.py, &self.store, project);
        let refreshable = |tree: &Tree, key: &str| {
            key.split_once(':')
                .is_some_and(|(project, id)| repair(tree, id, project).is_ok())
        };
        let report = store::counts(&db, &lanes, &tree_of, &refreshable, now)?;
        let timing = db.get("timing", "five_key_refresh")?;
        let modes: BTreeMap<_, _> = report.keys().map(|name| (name, mode(name))).collect();
        Ok(json!({"projects":report,"modes":modes,"five_key_refresh":timing}))
    }
}

/// Route one operation; a `code: message` error becomes the Keeper refusal of that code.
pub(super) unsafe extern "C" fn dispatch(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, _, args| {
        let call = Call {
            py,
            store: args.tuple_at(0)?,
            principal: args.tuple_at(1)?,
            body: args.tuple_at(2)?.decode_json()?,
        };
        let operation = call.body["op"].as_str().unwrap_or_default().to_owned();
        let mut roles = CLAIMANTS.to_vec();
        if matches!(operation.as_str(), "check" | "due" | "counts") {
            roles.push("router");
        }
        if !roles.contains(&call.role()?.as_str()) {
            return super::refuse(py, "forbidden", "this role may not use the spec gate");
        }
        let answer = match operation.as_str() {
            "check" => call.check(),
            "reserve" => call.reserve(),
            "lease" => call.lease(),
            "receipt" => call.receipt(),
            "release" => call.release(),
            "due" => call.due(),
            "counts" => call.counts(),
            _ => Err("validation: unknown spec_gate operation".into()),
        };
        match answer {
            Ok(answer) => py.json(&answer).map(Some),
            Err(error) => match error.split_once(": ") {
                Some((code, message))
                    if matches!(
                        code,
                        "forbidden" | "validation" | "conflict" | "spec_gate_unavailable"
                    ) =>
                {
                    super::refuse(py, code, message)
                }
                _ => Err(error),
            },
        }
    })
}
