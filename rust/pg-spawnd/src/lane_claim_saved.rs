//! Saved-epoch checks and the durable checkpoint for a bound lease return.

use super::{
    check_claim_binding, read_json, unknown, valid_key, valid_run_id, Call, Held, Refusal, Verb,
};
use crate::record_file::ReadError;
use pg_worker_core::run::record_io::atomic_write_private;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

/// Persist the last verified bound epoch before asking Keeper to retire it.
#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Transition {
    epoch: u64,
    run_id: String,
    holder: String,
}

/// Keep uncertain bound transitions alongside the backward-compatible epoch receipt.
pub(super) struct Journal {
    path: PathBuf,
    entries: BTreeMap<String, Transition>,
}

impl Journal {
    /// Load only valid transitions belonging to the record's run.
    pub(super) fn read(directory: &Path, run: Option<&str>) -> Result<Self, String> {
        let path = directory.join("lane-claim-transition.json");
        let invalid =
            || "saved bound claim transition is unreadable or names another run".to_owned();
        let entries: BTreeMap<String, Transition> = match read_json(&path) {
            Ok(value) => serde_json::from_value(value).map_err(|_| invalid())?,
            Err(ReadError::Missing) => BTreeMap::new(),
            Err(ReadError::Invalid) => return Err(invalid()),
        };
        if entries.iter().any(|(key, entry)| {
            !valid_key(key)
                || entry.epoch == 0
                || entry.holder.is_empty()
                || !valid_run_id(&entry.run_id)
                || Some(entry.run_id.as_str()) != run
        }) {
            return Err(invalid());
        }
        Ok(Self { path, entries })
    }

    /// Save the verified binding before adopting or returning the epoch.
    pub(super) fn remember(
        &mut self,
        key: &str,
        epoch: u64,
        run: &str,
        show: &Value,
    ) -> Result<(), String> {
        let holder = show["claimed_by"]
            .as_str()
            .filter(|holder| !holder.is_empty());
        let holder = holder
            .filter(|_| show["key"] == key)
            .ok_or("Keeper did not identify the bound claim holder and key")?;
        let entry = Transition {
            epoch,
            run_id: run.to_owned(),
            holder: holder.to_owned(),
        };
        if self.entries.get(key) == Some(&entry) {
            return Ok(());
        }
        self.entries.insert(key.to_owned(), entry);
        atomic_write_private(
            &self.path,
            serde_json::to_string(&self.entries).unwrap().as_bytes(),
        )
        .map_err(|error| format!("bound claim transition could not be saved: {error}"))
    }

    /// A normal terminal return settles the corresponding transition.
    pub(super) fn finish(&mut self, returned: &BTreeSet<String>) -> io::Result<()> {
        let before = self.entries.len();
        self.entries.retain(|key, _| !returned.contains(key));
        if before == self.entries.len() {
            return Ok(());
        }
        if self.entries.is_empty() {
            fs::remove_file(&self.path)
        } else {
            atomic_write_private(
                &self.path,
                serde_json::to_string(&self.entries).unwrap().as_bytes(),
            )
        }
    }
}

/// A saved lease is usable only on the most recent observation of its item.
pub(super) enum Current {
    Fresh,
    Existing {
        epoch: u64,
        owned: bool,
        show: Value,
    },
    Retry {
        run: String,
        after: u64,
    },
    ChangedBound,
}

impl Transition {
    /// Reconcile a lost write reply against a current open row or our exact bound claim.
    fn recover(&self, key: &str, show: &Value) -> Option<Current> {
        let epoch = show["epoch"]
            .as_u64()
            .filter(|epoch| *epoch >= self.epoch)?;
        if show["key"] != key {
            return None;
        }
        match show["state"].as_str()? {
            "open" => Some(Current::Retry {
                run: self.run_id.clone(),
                after: epoch,
            }),
            "claimed"
                if show["claimed_by"] == self.holder && show["claim_run_id"] == self.run_id =>
            {
                Some(Current::Existing {
                    epoch,
                    owned: true,
                    show: show.clone(),
                })
            }
            _ => None,
        }
    }
}

/// Keep only the last preflight observation eligible for reuse without another request.
#[derive(Default)]
pub(super) struct Checked {
    last: Option<(String, Value)>,
    bound: BTreeSet<String>,
}

impl Checked {
    /// Validate the saved roster before making any lease write.
    pub(super) fn preflight(
        call: &Call,
        keys: &[String],
        held: &Held,
        journal: Option<&Journal>,
    ) -> Result<Self, Refusal> {
        let mut checked = Self::default();
        for key in keys {
            if has_saved(held, journal, key) {
                let show = read(call, held, key)?;
                if held.own.contains_key(key)
                    && matching_epoch(held, key, &show).is_some()
                    && show["claim_run_id"].is_string()
                {
                    checked.bound.insert(key.clone());
                }
                checked.last = Some((key.clone(), show));
            }
        }
        Ok(checked)
    }

    /// Consume a current observation before adopting or returning the saved epoch.
    pub(super) fn current(
        &mut self,
        key: &str,
        call: &Call,
        held: &Held,
        journal: Option<&Journal>,
    ) -> Result<Current, Refusal> {
        let last = self.last.take();
        if !has_saved(held, journal, key) {
            return Ok(Current::Fresh);
        }
        let show = match last {
            Some((previous, show)) if previous == key => show,
            _ => read(call, held, key)?,
        };
        let matched = matching_epoch(held, key, &show);
        if let Some(entry) = journal.and_then(|journal| journal.entries.get(key)) {
            if let Some(current) = entry.recover(key, &show) {
                return Ok(current);
            }
            if matched.is_some() {
                return Err(unknown(
                    key,
                    "Keeper did not confirm the saved bound claim".into(),
                ));
            }
            return Ok(Current::ChangedBound);
        }
        let bound = self.bound.contains(key);
        if let Some(epoch) = matched {
            if bound && !show["claim_run_id"].is_string() {
                return Err(unknown(
                    key,
                    "Keeper no longer reports the saved claim binding".into(),
                ));
            }
            return Ok(Current::Existing {
                epoch,
                owned: held.own.contains_key(key),
                show,
            });
        }
        Ok(if bound {
            Current::ChangedBound
        } else {
            Current::Fresh
        })
    }
}

/// The saved epoch and any interrupted bound return are independent of the caller's proof.
fn has_saved(held: &Held, journal: Option<&Journal>, key: &str) -> bool {
    held.own.contains_key(key)
        || held.presented.contains_key(key)
        || journal.is_some_and(|journal| journal.entries.contains_key(key))
}

/// Only a current claimed epoch can match the saved or caller-presented epoch.
fn matching_epoch(held: &Held, key: &str, show: &Value) -> Option<u64> {
    let epoch = held
        .own
        .get(key)
        .or_else(|| held.presented.get(key))
        .copied()?;
    (show["state"] == "claimed" && show["epoch"].as_u64() == Some(epoch)).then_some(epoch)
}

/// Preserve the independent binding check for every launcher-presented epoch.
fn read(call: &Call, held: &Held, key: &str) -> Result<Value, Refusal> {
    let show = call(Verb::Show(key)).map_err(|error| unknown(key, error))?;
    if held.presented.contains_key(key) || matching_epoch(held, key, &show).is_some() {
        check_claim_binding(&show, held.run_id.as_deref()).map_err(|error| unknown(key, error))?;
    }
    Ok(show)
}
