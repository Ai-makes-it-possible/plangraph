//! Bind receipt reads to the writer and to controller-owned facts.
use super::{BatchIdentity, Run};
use pg_worker_core::{
    hosts::names::{host_id, same_host, KnownNames},
    run::{
        chain_record::{self, label, ChainRecord, Evidence, Step},
        record::{run_dir, valid_item_key, valid_run_id},
        record_file::{self, ReadError},
        review_signal::is_origin_copy,
    },
};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io, path::Path};

pub(crate) struct RunSources {
    pub runs: Vec<Run>,
    pub problems: Vec<&'static str>,
    pub unmatched: Vec<UnmatchedRun>,
}

pub(crate) struct UnmatchedRun {
    pub computer: String,
    pub repository: String,
    pub started: i64,
}

/// Read retained writers and the authenticated owner snapshot, recording incomplete sources.
pub(crate) fn read(state: &Path, local_computer: &str, known: &KnownNames) -> RunSources {
    let mut problems = Vec::new();
    let mut unmatched = Vec::new();
    let snapshot = match record_file::read_json(&state.join("run-lifecycle/owner-projection.json"))
    {
        Ok(snapshot)
            if snapshot["hosts"]
                .as_object()
                .is_some_and(|hosts| hosts.values().all(|owner| owner["runs"].is_object())) =>
        {
            snapshot
        }
        result => {
            problems.push(if matches!(result, Err(ReadError::Missing)) {
                "Remote batch records are unavailable: owner-projection.json is missing."
            } else {
                "Remote batch records are unavailable: owner-projection.json is unreadable or invalid."
            });
            Value::Null
        }
    };
    let remote = remote(&snapshot);
    let local = host_id(local_computer, known);
    let matches_local = |name: &str| name == "local" || same_host(name, &local, known);
    let mut runs = BTreeMap::new();
    match fs::read_dir(state.join("runs")) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let Some(id) = entry
                    .file_name()
                    .to_str()
                    .filter(|id| valid_run_id(id))
                    .map(str::to_owned)
                else {
                    continue;
                };
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                let path = entry.path();
                let Ok(base) = record_file::read_json(&path.join("record.json")) else {
                    continue;
                };
                if base["run_id"] != id || is_origin_copy(&base) {
                    continue;
                }
                let name = base["host"].as_str().unwrap_or_default();
                let (computer, receipts) = if matches_local(name) {
                    let receipts = Step::ALL
                        .into_iter()
                        .filter_map(|step| {
                            let mut row = chain_record::read(&path, step).ok()?;
                            normalize_admission(&mut row, &local, matches_local);
                            Some((step, row))
                        })
                        .collect();
                    (local.clone(), receipts)
                } else {
                    if remote.contains_key(id.as_str()) {
                        continue;
                    }
                    let computer = if label(name, 63) { name } else { "" }.to_owned();
                    if let (Some(repo), Some(started)) = (
                        base["repository"].as_str(),
                        super::super::runs::seconds(&base["started"]),
                    ) {
                        unmatched.push(UnmatchedRun {
                            computer: computer.clone(),
                            repository: repo.into(),
                            started,
                        });
                    }
                    (computer, Vec::new())
                };
                runs.insert(
                    id.clone(),
                    Run {
                        id,
                        computer,
                        batch: identity(&base),
                        receipts,
                    },
                );
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => problems.push("Local batch records could not be read."),
    }
    for (id, (host, base)) in remote {
        // A retained writer record takes precedence over a fetched copy of it.
        runs.entry(id.to_owned()).or_insert_with(|| {
            let path = run_dir(state, id).expect("validated writer run ID");
            let receipts = Step::ALL
                .into_iter()
                .filter_map(|step| {
                    let mut row = if step.controller_owned() {
                        chain_record::read(&path, step).ok()
                    } else {
                        let digest = base["chain"][step.file()].as_str()?;
                        chain_record::read_fetched(&path, step, digest).ok()
                    }?;
                    normalize_admission(&mut row, host, |name| same_host(name, host, known));
                    Some((step, row))
                })
                .collect();
            Run {
                id: id.into(),
                computer: host.into(),
                batch: identity(base),
                receipts,
            }
        });
    }
    RunSources {
        runs: runs.into_values().collect(),
        problems,
        unmatched,
    }
}

/// Keep the receipt on its verified writer when the admission used another name for it.
fn normalize_admission(row: &mut ChainRecord, computer: &str, matches: impl Fn(&str) -> bool) {
    if let Evidence::Admission(admission) = &mut row.evidence {
        if matches(&admission.computer) {
            computer.clone_into(&mut admission.computer);
        }
    }
}

/// A remote receipt's provenance is the authenticated host map, never a host field in a local copy.
fn remote(snapshot: &Value) -> BTreeMap<&str, (&str, &Value)> {
    let mut by_id = BTreeMap::new();
    for (host, owner) in snapshot["hosts"].as_object().into_iter().flatten() {
        if !label(host, 63) {
            continue;
        }
        for (id, row) in owner["runs"].as_object().into_iter().flatten() {
            if valid_run_id(id) && row["run_id"] == *id && !is_origin_copy(row) {
                by_id
                    .entry(id.as_str())
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some((host.as_str(), row)));
            }
        }
    }
    by_id
        .into_iter()
        .filter_map(|(id, row)| Some((id, row?)))
        .collect()
}

/// A writer record may introduce a batch before any producer has filed a receipt.
fn identity(row: &Value) -> Option<BatchIdentity> {
    let id = row["batch_id"]
        .as_str()
        .or_else(|| row["pick_id"].as_str())?;
    let repo = row["repository"].as_str()?;
    let items = row["item_keys"]
        .as_array()?
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|key| valid_item_key(key))
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()?;
    (label(id, 128) && !items.is_empty()).then_some(BatchIdentity {
        id: id.into(),
        repo: repo.into(),
        items,
        at: super::super::runs::seconds(&row["started"])?,
    })
}
