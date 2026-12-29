//! Claim ownership across activation, rollback and terminal cleanup.

use super::{saved::Journal, Call, Verb};
use pg_worker_core::run::record_io::atomic_write_private;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

/// The claims one start releases when it is dropped.
#[derive(Default)]
pub struct Claims {
    call: Option<Call>,
    held: BTreeMap<String, u64>,
    bound: BTreeMap<String, String>,
    adopted: BTreeSet<String>,
    file: Option<PathBuf>,
    pub(super) journal: Option<Journal>,
    terminal: bool,
    /// A writer may be running: a drop leaves the claims to their lease.
    started: bool,
}

impl std::fmt::Debug for Claims {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Claims")
            .field("held", &self.held)
            .finish()
    }
}

impl Claims {
    /// The epochs of the claims this start releases.
    pub fn epochs(&self) -> &BTreeMap<String, u64> {
        &self.held
    }

    /// The writer keeps running or keeps its keys: leave the claims to their lease.
    pub fn keep(mut self) {
        self.started = true;
    }

    /// From here a writer may be running, so a drop no longer releases.
    pub fn started(&mut self) {
        self.started = true;
    }

    /// The writer is known to have stopped: release the claims.
    pub fn release(mut self) {
        self.started = false;
        self.terminal = true;
    }

    /// End a supervised run: a stopped writer keeps its keys, any other end releases them.
    pub fn end(mut self, record: &Value) {
        if record["status"] == "stopped" {
            self.keep();
        } else {
            self.terminal = true;
        }
    }
}

impl Drop for Claims {
    fn drop(&mut self) {
        let Some(call) = self.call.clone() else {
            return;
        };
        if self.started || self.held.is_empty() {
            return;
        }
        let mut returned = BTreeSet::new();
        self.held.retain(|key, epoch| {
            if !self.terminal && self.adopted.contains(key) {
                return true;
            }
            let result = release(&call, key, *epoch, self.bound.get(key).map(String::as_str));
            if let Err(error) = &result {
                eprintln!("lane guard: claim on {key} stays until its lease ends: {error}");
            } else {
                returned.insert(key.clone());
            }
            result.is_err()
        });
        if !returned.is_empty() {
            if let Err(error) = self.save_returns(&returned) {
                eprintln!("lane guard: could not record returned claims: {error}");
            }
        }
    }
}

impl Claims {
    /// Keep adopted and unconfirmed epochs in the receipt. A rollback keeps bound retry intent.
    fn save_returns(&mut self, returned: &BTreeSet<String>) -> io::Result<()> {
        if let Some(file) = &self.file {
            if self.held.is_empty() {
                fs::remove_file(file)?;
            } else {
                save_epochs(file, &self.held)?;
            }
        }
        if self.terminal {
            if let Some(journal) = &mut self.journal {
                journal.finish(returned)?;
            }
        }
        Ok(())
    }
}

/// Commit the legacy-compatible map of held epochs.
fn save_epochs(file: &Path, epochs: &BTreeMap<String, u64>) -> io::Result<()> {
    atomic_write_private(file, json!(epochs).to_string().as_bytes())
}

/// Return a lease. A bound return is confirmed only by Keeper's acknowledgement of the key.
fn release(call: &Call, key: &str, epoch: u64, bound: Option<&str>) -> Result<(), String> {
    let reply = call(Verb::Release(key, epoch, bound))?;
    if let Some(error) = reply.get("error") {
        return Err(error.to_string());
    }
    if bound.is_some() && reply["key"] != key {
        return Err("Keeper did not confirm the bound claim release".into());
    }
    Ok(())
}

impl Claims {
    /// Create a guard that initially rolls back only this attempt's new grants.
    pub(super) fn new(call: Call, journal: Option<Journal>) -> Self {
        let mut claims = Self::default();
        claims.call = Some(call);
        claims.journal = journal;
        claims
    }

    /// Persist the admitted epochs before handing the guard to the writer.
    pub(super) fn persist(&mut self, file: PathBuf) -> Result<(), String> {
        if !self.held.is_empty() {
            save_epochs(&file, &self.held)
                .map_err(|error| format!("lane claim could not be saved: {error}"))?;
            self.file = Some(file);
        }
        Ok(())
    }

    /// Register a grant acquired in this attempt for rollback until the writer starts.
    pub(super) fn acquired(&mut self, key: &str, epoch: u64, bound: Option<String>) {
        self.held.insert(key.to_owned(), epoch);
        if let Some(run) = bound {
            self.bound.insert(key.to_owned(), run);
        }
    }

    /// Adopt an existing owned lease while keeping it outside startup rollback.
    pub(super) fn adopt(&mut self, key: &str, epoch: u64, show: &Value) -> Result<(), String> {
        if let Some(run) = show["claim_run_id"].as_str() {
            if let Some(journal) = &mut self.journal {
                journal.remember(key, epoch, run, show)?;
            }
            self.bound.insert(key.to_owned(), run.to_owned());
        }
        self.held.insert(key.to_owned(), epoch);
        self.adopted.insert(key.to_owned());
        Ok(())
    }

    /// Journal a bound lease before returning it and preserve the run on reacquisition.
    pub(super) fn retire(
        &mut self,
        call: &Call,
        key: &str,
        epoch: u64,
        show: &Value,
    ) -> Result<Option<(String, u64)>, String> {
        if let Some(run) = show["claim_run_id"].as_str() {
            self.journal
                .as_mut()
                .ok_or("bound claim transition needs a saved receipt")?
                .remember(key, epoch, run, show)?;
            release(call, key, epoch, Some(run))?;
            Ok(Some((run.to_owned(), epoch)))
        } else {
            let _ = release(call, key, epoch, None);
            Ok(None)
        }
    }
}
