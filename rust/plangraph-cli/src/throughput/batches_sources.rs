//! Bind receipt reads to the writer and to controller-owned facts.
use super::{BatchIdentity, Run};
use pg_worker_core::run::{
    chain_record::{self, label, Step},
    record::{run_dir, valid_item_key, valid_run_id},
    record_file,
    review_signal::is_origin_copy,
};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io, path::Path};

/// Read retained writer folders and the daemon's authenticated owner snapshot.
pub(crate) fn read(state: &Path, local_computer: &str) -> io::Result<Vec<Run>> {
    let snapshot = record_file::read_json(&state.join("run-lifecycle/owner-projection.json"))
        .unwrap_or_default();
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
                let Some(computer) = base["host"].as_str().filter(|name| label(name, 63)) else {
                    continue;
                };
                if base["run_id"] != id || computer != local_computer || is_origin_copy(&base) {
                    continue;
                }
                let receipts = Step::ALL
                    .into_iter()
                    .filter_map(|step| chain_record::read(&path, step).ok().map(|row| (step, row)))
                    .collect();
                runs.insert(
                    id.clone(),
                    Run {
                        id,
                        computer: computer.into(),
                        batch: identity(&base),
                        receipts,
                    },
                );
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for (id, (host, base)) in remote(&snapshot) {
        // A retained writer record takes precedence over a fetched copy of it.
        runs.entry(id.to_owned()).or_insert_with(|| {
            let path = run_dir(state, id).expect("validated writer run ID");
            let receipts = Step::ALL
                .into_iter()
                .filter_map(|step| {
                    let row = if step.controller_owned() {
                        chain_record::read(&path, step).ok()
                    } else {
                        let digest = base["chain"][step.file()].as_str()?;
                        chain_record::read_fetched(&path, step, digest).ok()
                    }?;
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
    Ok(runs.into_values().collect())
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
