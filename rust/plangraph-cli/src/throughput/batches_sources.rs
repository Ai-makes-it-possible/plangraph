//! Bind receipt reads to the writer and to controller-owned facts.
use super::super::runs::seconds;
use super::{
    steps::{Observation, Show},
    BatchIdentity, Run, Slot, FOREIGN, UNREADABLE,
};
use pg_worker_core::{
    hosts::names::{host_id, same_host, KnownNames},
    run::{
        chain_record::{
            self, Admission, ForeignOwner, Install, Landing, LandingQueue, Outcome, Pick, Vote,
            Write,
        },
        record::{valid_item_key, valid_run_id},
        record_file::{self, ReadError},
        review_signal::is_origin_copy,
    },
};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, fs, io, path::Path};

// The daemon projection contains retained runs across the fleet, unlike one run record.
const PROJECTION_LIMIT: u64 = 64 * 1024 * 1024;
// Match the freshness window used by the daemon's owner poll.
const POLL_FRESH_SECONDS: i64 = 45;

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

#[derive(Default, Deserialize)]
struct Snapshot {
    hosts: BTreeMap<String, Owner>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Owner {
    runs: BTreeMap<String, Value>,
    current_at: Option<i64>,
}

/// Read retained writers and report incomplete local or remote sources.
pub(crate) fn read(state: &Path, local_computer: &str, known: &KnownNames, now: i64) -> RunSources {
    let mut problems = Vec::new();
    let mut unmatched = Vec::new();
    let snapshot = snapshot(state, now, &mut problems);
    let mut remote = remote(&snapshot);
    let local = host_id(local_computer, known);
    let matches_local = |name: &str| name == "local" || same_host(name, &local, known);
    let entries = fs::read_dir(state.join("runs"));
    if entries
        .as_ref()
        .is_err_and(|e| e.kind() != io::ErrorKind::NotFound)
    {
        problems.push("Local batch records could not be read.");
    }
    let mut runs = Vec::new();
    let mut unreadable = false;
    for entry in entries.into_iter().flatten() {
        let (id, base) = match entry.map_err(|_| ReadError::Invalid).and_then(local_record) {
            Ok(Some(record)) => record,
            Ok(None) => continue,
            Err(_) => {
                unreadable = true;
                continue;
            }
        };
        let name = base["host"].as_str().unwrap_or_default();
        let started = seconds(&base["started"]);
        let (computer, (receipts, gaps)) = if matches_local(name) {
            remote.remove(id.as_str());
            (
                local.clone(),
                receipts(state, &id, None, &local, matches_local),
            )
        } else {
            if remote.contains_key(id.as_str()) {
                continue;
            }
            let computer = if label(name, 63) { name } else { "" }.to_owned();
            if let (Some(repo), Some(started)) = (base["repository"].as_str(), started) {
                unmatched.push(UnmatchedRun {
                    computer: computer.clone(),
                    repository: repo.into(),
                    started,
                });
            }
            let gaps = super::Stage::ALL[..7]
                .iter()
                .map(|stage| (Slot::Stage(*stage), FOREIGN))
                .collect();
            (computer, (Vec::new(), gaps))
        };
        runs.push(Run {
            id,
            computer,
            batch: identity(&base),
            started,
            receipts,
            gaps,
        });
    }
    if unreadable {
        problems.push("Local batch evidence is incomplete: a run's record.json could not be read or verified.");
    }
    for (id, (host, base)) in remote {
        let (receipts, gaps) = receipts(state, id, Some(host), host, |name| {
            same_host(name, host, known)
        });
        runs.push(Run {
            id: id.into(),
            computer: host.into(),
            batch: identity(base),
            started: seconds(&base["started"]),
            receipts,
            gaps,
        });
    }
    RunSources {
        runs,
        problems,
        unmatched,
    }
}

/// Read a real run directory and skip origin copies in the retained local records.
fn local_record(entry: fs::DirEntry) -> Result<Option<(String, Value)>, ReadError> {
    let name = entry.file_name();
    let Some(id) = name.to_str().filter(|id| valid_run_id(id)) else {
        return Ok(None);
    };
    if !entry.file_type().map_err(|_| ReadError::Invalid)?.is_dir() {
        return Ok(None);
    }
    let base = record_file::read_json(&entry.path().join("record.json"))?;
    if base["run_id"] != id {
        return Err(ReadError::Invalid);
    }
    Ok((!is_origin_copy(&base)).then(|| (id.into(), base)))
}

/// Read the fleet projection within its own limit and report any unfinished poll.
fn snapshot(state: &Path, now: i64, problems: &mut Vec<&'static str>) -> Snapshot {
    let path = state.join("run-lifecycle/owner-projection.json");
    match record_file::read_bytes_with_limit(&path, PROJECTION_LIMIT).and_then(|bytes| {
        serde_json::from_slice::<Snapshot>(&bytes).map_err(|_| ReadError::Invalid)
    }) {
        Ok(snapshot) => {
            if snapshot.error.is_some()
                || snapshot.hosts.values().any(|host| {
                    host.current_at.is_none_or(|at| {
                        !(0..=POLL_FRESH_SECONDS).contains(&now.saturating_sub(at))
                    })
                })
            {
                problems.push("Remote batch evidence may be stale: owner-projection.json did not finish polling every host recently.");
            }
            snapshot
        }
        Err(error) => {
            problems.push(match error {
                ReadError::Missing => "Remote batch records are unavailable: owner-projection.json is missing.",
                ReadError::Invalid => "Remote batch records are unavailable: owner-projection.json is unreadable or invalid.",
            });
            Snapshot::default()
        }
    }
}

type Receipts = (Vec<(Slot, Observation)>, BTreeMap<Slot, &'static str>);

/// Collect the receipt or the read fault for each writer and controller slot.
fn receipts(
    state: &Path,
    run: &str,
    owner: Option<&str>,
    computer: &str,
    matches: impl Fn(&str) -> bool,
) -> Receipts {
    let rows = [
        read_step::<Pick>(state, run, owner),
        read_step::<Admission>(state, run, owner),
        read_step::<Write>(state, run, owner),
        read_step::<Vote>(state, run, owner),
        read_step::<Landing>(state, run, owner),
        read_step::<Install>(state, run, owner),
        read_step::<Outcome>(state, run, None),
        read_step::<LandingQueue>(state, run, None),
    ];
    let (mut receipts, mut gaps) = Receipts::default();
    for (slot, result) in rows {
        match result {
            Ok(Some(mut row)) => {
                if let Some(name) = row.writer.as_mut().filter(|name| matches(name)) {
                    computer.clone_into(name);
                }
                receipts.push((slot, row));
            }
            Ok(None) => {}
            Err(reason) => {
                gaps.insert(slot, reason);
            }
        }
    }
    (receipts, gaps)
}

/// Read a typed step from the writer or from the controller that owns its receipt.
fn read_step<T: Show>(
    state: &Path,
    run: &str,
    owner: Option<&str>,
) -> (Slot, Result<Option<Observation>, &'static str>) {
    let receipt = match owner {
        Some(owner) => chain_record::read_fetched::<T>(state, run, owner),
        None => chain_record::read(state, run),
    };
    let result = receipt
        .map(|row| row.map(Observation::from_receipt))
        .map_err(|error| {
            if error
                .get_ref()
                .is_some_and(|cause| cause.is::<ForeignOwner>())
            {
                FOREIGN
            } else {
                UNREADABLE
            }
        });
    (T::SLOT, result)
}

/// Retain bounded labels suitable for a public batch or computer name.
fn label(text: &str, limit: usize) -> bool {
    (1..=limit).contains(&text.len())
        && text.as_bytes()[0].is_ascii_alphanumeric()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// A remote receipt's provenance is the authenticated host map, never a host field in a local copy.
fn remote(snapshot: &Snapshot) -> BTreeMap<&str, (&str, &Value)> {
    let mut by_id = BTreeMap::new();
    for (host, owner) in &snapshot.hosts {
        if !label(host, 63) {
            continue;
        }
        for (id, row) in &owner.runs {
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
    let repo = row["repository"].as_str()?.to_ascii_lowercase();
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
        repo,
        items,
        at: seconds(&row["started"])?,
    })
}
