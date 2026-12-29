//! Verify retained run owners and read typed receipts with their transport attribution.
use super::{chain_record, same_host, Fact, KnownNames, Path, Receipt, Step};
use pg_worker_core::{
    hosts::names::host_id,
    run::{record::valid_run_id, record_file, review_signal::is_origin_copy},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io};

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

/// Discover authenticated remote writers and locally owned run records.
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
    let snapshot = record_file::read_json(&state.join("run-lifecycle/owner-projection.json"));
    if let Some(hosts) = snapshot
        .as_ref()
        .ok()
        .and_then(|value| value["hosts"].as_object())
    {
        for (host, owner) in hosts
            .iter()
            .filter(|(host, _)| !same_host(host, local, known))
        {
            let Some(entries) = owner["runs"].as_object() else {
                issues.push(Issue::OwnerSnapshot);
                continue;
            };
            for (id, row) in entries {
                if !host.is_empty()
                    && valid_run_id(id)
                    && row["run_id"] == *id
                    && !is_origin_copy(row)
                {
                    register(id, host, true);
                }
            }
        }
    } else {
        issues.push(Issue::OwnerSnapshot);
    }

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
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            issues.push(Issue::UnreadableRun(id.into()));
            continue;
        }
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
    runs.into_iter()
        .filter_map(|(id, writer)| match writer {
            Some(writer) => Some((id, writer)),
            None => {
                issues.push(Issue::ConflictingOwner(id));
                None
            }
        })
        .collect()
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
