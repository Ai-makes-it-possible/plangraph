//! Verify retained run owners and read typed receipts with their transport attribution.
use super::{chain_record, same_host, Fact, KnownNames, Path, Receipt, Step};
use pg_worker_core::{
    hosts::names::host_id,
    run::{record::valid_run_id, record_file, review_signal::is_origin_copy},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
};

#[derive(Debug, PartialEq, Eq)]
pub(in super::super) enum Issue {
    OwnerSnapshot,
    LocalRecords,
    UnreadableRun(String),
    ConflictingOwner(String),
    Unidentified(String),
}

pub(super) struct Writer {
    pub computer: String,
    pub remote: bool,
}

/// The daemon's aggregate needs its own limit. Read one inode and reject truncation.
fn owner_snapshot(state: &Path) -> Option<Value> {
    const LIMIT: u64 = 64 * 1024 * 1024;
    let file = record_file::open_record(&state.join("run-lifecycle/owner-projection.json")).ok()?;
    if file.metadata().ok()?.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= LIMIT)
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten()
}

/// A canonical receipt path makes a run relevant even if its contents are unreadable.
fn has_chain(run: &Path) -> bool {
    let chain = run.join("chain");
    chain.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        && [
            chain_record::Pick::FILE,
            chain_record::Admission::FILE,
            chain_record::Write::FILE,
            chain_record::Vote::FILE,
            chain_record::Landing::FILE,
            chain_record::LandingQueue::FILE,
            chain_record::Install::FILE,
            chain_record::Outcome::FILE,
        ]
        .iter()
        .any(|file| chain.join(file).symlink_metadata().is_ok())
}

/// Discover ownership only for local directories with batch receipt evidence.
pub(super) fn writers(
    state: &Path,
    local: &str,
    known: &KnownNames,
    issues: &mut Vec<Issue>,
) -> BTreeMap<String, Writer> {
    let root = state.join("runs");
    if root.is_symlink() {
        issues.push(Issue::LocalRecords);
        return BTreeMap::new();
    }
    let mut candidates = BTreeSet::new();
    let mut runs = BTreeMap::new();
    let mut register = |id: &str, host: &str, remote| {
        runs.entry(id.to_owned())
            .and_modify(|candidate| *candidate = None)
            .or_insert_with(|| {
                Some(Writer {
                    computer: host_id(host, known),
                    remote,
                })
            });
    };
    let entries = fs::read_dir(root);
    if entries
        .as_ref()
        .is_err_and(|error| error.kind() != io::ErrorKind::NotFound)
    {
        issues.push(Issue::LocalRecords);
    }
    for entry in entries.into_iter().flatten() {
        let Ok(entry) = entry else {
            issues.push(Issue::LocalRecords);
            continue;
        };
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| valid_run_id(id)) else {
            continue;
        };
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) || !has_chain(&entry.path()) {
            continue;
        }
        candidates.insert(id.to_owned());
        match record_file::read_json(&entry.path().join("record.json")) {
            Ok(row) if row["run_id"] == id => {
                let local_host = row["host"]
                    .as_str()
                    .is_some_and(|host| host == "local" || same_host(host, local, known));
                if !is_origin_copy(&row) && local_host {
                    register(id, local, false);
                }
            }
            _ => issues.push(Issue::UnreadableRun(id.into())),
        }
    }
    if candidates.is_empty() {
        return BTreeMap::new();
    }

    let snapshot = owner_snapshot(state);
    let hosts = snapshot.as_ref().and_then(|row| row["hosts"].as_object());
    let mut unavailable = hosts.is_none();
    for (host, owner) in hosts
        .into_iter()
        .flatten()
        .filter(|(host, _)| !host.is_empty() && !same_host(host, local, known))
    {
        let Some(entries) = owner["runs"].as_object() else {
            unavailable = true;
            continue;
        };
        for (id, row) in entries {
            if candidates.contains(id) && row["run_id"] == *id && !is_origin_copy(row) {
                register(id, host, true);
            }
        }
    }
    let mut unresolved = false;
    let writers = candidates
        .into_iter()
        .filter_map(|id| match runs.remove(&id) {
            Some(Some(writer)) => Some((id, writer)),
            Some(None) => {
                issues.push(Issue::ConflictingOwner(id));
                None
            }
            None => {
                unresolved = true;
                issues.push(Issue::Unidentified(id));
                None
            }
        })
        .collect();
    if unresolved && unavailable {
        issues.push(Issue::OwnerSnapshot);
    }
    writers
}

/// Decode the provenance and original typed payload in the same canonical read.
#[derive(Deserialize, Serialize, PartialEq)]
struct Sourced<T> {
    fetched_from: Option<String>,
    #[serde(flatten)]
    detail: T,
}

impl<T: Step> Step for Sourced<T> {
    const FILE: &'static str = T::FILE;
    const GOOD: &'static [&'static str] = T::GOOD;

    /// Keep the original payload validator for local and imported receipts.
    fn valid(&self, common: &chain_record::Common) -> bool {
        self.detail.valid(common)
    }
}

/// Accept the transport marker only for the expected writer or controller host.
pub(super) fn read<T: Step>(
    state: &Path,
    run: &str,
    expected: Option<&str>,
    known: &KnownNames,
) -> Fact<T> {
    if state.join("runs").join(run).is_symlink() {
        return Fact::Unreadable;
    }
    let canonical = |host| host_id(host, known);
    match chain_record::read::<Sourced<T>>(state, run) {
        Ok(Some(Receipt { common, detail }))
            if detail.fetched_from.as_deref().map(canonical) == expected.map(canonical) =>
        {
            Fact::Recorded(Receipt {
                common,
                detail: detail.detail,
            })
        }
        Ok(None) => Fact::Missing,
        _ => Fact::Unreadable,
    }
}
