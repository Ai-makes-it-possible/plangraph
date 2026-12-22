//! `POST /v1/spec_gate`: preflight, refresh reservation, spec-only lease, receipt and counts.
use super::access::{call_store, judge, tree_for, unlocked};
use super::views::{report, READ_ONLY};
use super::{items, mode, write, DbLedger};
use crate::{
    keeper_policy::project_spec_gate::store::{self, Lane, Ledger, Receipt},
    spec::refresh::repair,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

use super::super::super::{
    batch::{invoke, passing},
    Object, Python, Raw, Result,
};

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

    /// A write transaction that first revalidates the authenticated principal.
    fn write<T>(&self, work: impl FnOnce(&DbLedger<'_>, f64) -> Result<T>) -> Result<T> {
        let db = DbLedger::new(self.py, &self.store)?;
        let now = self.now()?;
        write(self.py, &self.store, || {
            call_store(&self.store, "_check_principal", &[&self.principal])?;
            work(&db, now)
        })
    }

    /// Findings for the lanes among `keys`; blocked ones join the refresh-due list.
    fn check(&self) -> Result<Value> {
        let rows = items(&self.store)?;
        let keys = self.keys()?;
        let lane = |key: &String| {
            rows.iter()
                .find(|item| item["key"] == *key && item["kind"] == "lane")
        };
        let lanes: Vec<String> = keys
            .iter()
            .filter(|key| lane(key).is_some())
            .cloned()
            .collect();
        let mut readings: BTreeMap<_, _> = lanes
            .iter()
            .cloned()
            .zip(judge(self.py, &self.store, &lanes)?)
            .collect();
        let asker = self.name()?;
        let mut answers = Vec::new();
        for key in keys {
            let (Some(item), Some(judged)) = (lane(&key), readings.remove(&key)) else {
                answers.push(json!({"key":key,"code":null}));
                continue;
            };
            let project = item["project"].as_str().unwrap_or_default();
            let (code, detail) = if item["state"] == "claimed" {
                let row = call_store(&self.store, "_item", &[&self.py.text(&key)?])?;
                let mut answer = report(self.py, &self.store, &row, &judged, Some(&asker))?;
                (answer["code"].take(), answer["detail"].take())
            } else {
                let verdict = self.write(|db, now| {
                    let judged = judged.as_ref().map_err(String::as_str);
                    store::check(db, judged, &key, now, true)
                })?;
                (json!(verdict.code), json!(verdict.detail))
            };
            answers.push(json!({"key":key,"mode":mode(project),"code":code,"detail":detail}));
        }
        Ok(json!({"items":answers}))
    }

    fn reserve(&self) -> Result<Value> {
        let (keys, holder) = (self.keys()?, self.name()?);
        let mut entropy = [0u8; 8];
        getrandom::fill(&mut entropy).map_err(|_| "no entropy for a refresh run id")?;
        let run = format!("refresh-{:016x}", u64::from_le_bytes(entropy));
        let reservation = self.write(|db, now| store::reserve(db, &keys, &run, &holder, now))?;
        Ok(json!(reservation))
    }

    fn lease(&self) -> Result<Value> {
        let (keys, run, holder) = (self.keys()?, self.run()?, self.name()?);
        let rows = items(&self.store)?;
        if let Some(key) = keys
            .iter()
            .find(|key| !rows.iter().any(|item| item["key"] == **key))
        {
            return Err(format!("validation: {key} is not a Keeper item"));
        }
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
        let tree = unlocked(self.py, || Ok(tree_for(self.py, &self.store, project)))?
            .map_err(|error| format!("spec_gate_unavailable: {error}"))?;
        let verified = unlocked(self.py, || {
            Ok(self
                .py
                .native(|| store::verify(&tree, &receipt.tip, &receipt.key)))
        })?;
        let holder = self.name()?;
        self.write(|db, now| {
            let verified = verified.as_ref().map_err(String::as_str);
            store::receipt(db, &tree, verified, &receipt, &holder, now)
                .map_err(|error| format!("conflict: {error}"))
        })?;
        Ok(json!({"key":receipt.key,"confirmed":receipt.tip}))
    }

    fn release(&self) -> Result<Value> {
        let (run, holder) = (self.run()?, self.name()?);
        self.write(|db, now| store::release(db, run, &holder, now))?;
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
        let groups: Value =
            call_store(&self.store, "_ready_groups", &[&none, &none])?.decode_json()?;
        let rows = items(&self.store)?;
        let ready = groups["items"].as_array().into_iter().flatten();
        let live = rows.iter().filter(|item| item["state"] == "claimed");
        // A lane claimed while ready was being read counts once, as live.
        let mut found = BTreeMap::new();
        for (item, live) in ready
            .map(|item| (item, false))
            .chain(live.map(|item| (item, true)))
        {
            let (Some(key), Some(project)) = (item["key"].as_str(), item["project"].as_str())
            else {
                continue;
            };
            if item["kind"] == "lane" && self.sees(project)? {
                found.insert(key.to_owned(), (project, live));
            }
        }
        let keys: Vec<String> = found.keys().cloned().collect();
        let readings = judge(self.py, &self.store, &keys)?;
        let lanes = unlocked(self.py, || {
            Ok(self.py.native(|| {
                found
                    .iter()
                    .zip(readings)
                    .map(|((key, (project, live)), judged)| {
                        let id = key.split_once(':').map_or("", |parts| parts.1);
                        let refreshable = judged.as_ref().is_ok_and(|judged| {
                            judged.found.code == Some("spec_stale")
                                && repair(&judged.tree, id, project).is_ok()
                        });
                        Lane {
                            key,
                            project,
                            live: *live,
                            judged,
                            refreshable,
                        }
                    })
                    .collect::<Vec<_>>()
            }))
        })?;
        let db = DbLedger::new(self.py, &self.store)?;
        let report = store::counts(&db, &lanes, self.now()?)?;
        let timing = db.get("timing", "five_key_refresh")?;
        let modes: BTreeMap<_, _> = report.keys().map(|name| (name, mode(name))).collect();
        Ok(json!({"projects":report,"modes":modes,"five_key_refresh":timing}))
    }
}

/// Route one operation; a `code: message` error becomes the Keeper refusal of that code.
pub(super) unsafe extern "C" fn dispatch(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, _, args| passing(py, route(py, &args)))
}

fn route<'py>(py: &'py Python, args: &Object<'py>) -> Result<Option<Object<'py>>> {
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
    READ_ONLY.set(false);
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
        Ok(answer) => {
            READ_ONLY.set(matches!(operation.as_str(), "due" | "counts"));
            py.json(&answer).map(Some)
        }
        // A refusal or a lost session already pending keeps its own class.
        Err(error) if py.pending() => Err(error),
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
}
