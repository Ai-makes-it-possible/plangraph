//! This computer's run records as a tick sees them. The tick reads them itself and gives the
//! spawner's listing an empty state folder, so that the listing answers for the other computers
//! only: a listing of its own records reads and prints every run ever made.
//!
//! An ended run whose status releases its ownership is left out, and after its first read not
//! even opened (`pg_worker_core::run::ended_runs`). It cannot hold a place: every count, scope
//! and conflict the tick judges takes active runs only (`Run::active`). Where an ended record is
//! asked for by name, it is read: a launch receipt, an unsettled start and a row another
//! computer lists for the same run.

use super::adapters::{output_within, spawner_listing};
use super::{places, receipts, sources, Env};
use pg_worker_core::run::ended_runs::{self, Index, Scan, Wanted};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The index of ended records, beside the feeder's other state.
const INDEX: &str = ".local/state/plangraph/feeder/ended-runs.json";
/// What the spawner's own listing gives this reconciliation.
const RECONCILE_CAP: Duration = Duration::from_secs(10);

/// Name the runs the launch receipts stand for: the tick asks whether each has ended. A state
/// folder that cannot be listed refuses the tick where the receipts are read in full.
pub(super) fn want_receipts(state: &Path, wanted: &mut Wanted) {
    for path in receipts::receipt_paths(state).unwrap_or_default() {
        let receipt = sources::read_json(&path);
        let named = receipt
            .ok()
            .and_then(|r| r["run_id"].as_str().map(str::to_owned));
        wanted.ids.extend(named);
    }
}

/// The spawner's listing without the records of this computer. The folder returned is its empty
/// state and goes with the value.
pub(super) fn others(env: &Env, repo: &Path) -> Result<(Command, tempfile::TempDir), String> {
    let empty = tempfile::tempdir().map_err(|error| format!("no empty state: {}", error.kind()))?;
    let mut listing = spawner_listing(env, repo);
    listing.env("PLANGRAPH_SPAWN_STATE", empty.path());
    Ok((listing, empty))
}

/// Read the records of this computer; `keep` stores which of them have ended. A record that
/// cannot be turned into a run is never left out, so that it still refuses the tick.
pub(super) fn scan(env: &Env, home: &Path, wanted: &Wanted, keep: bool) -> Scan {
    let runs = places::spawner_state(env, home).join("runs");
    let path = home.join(INDEX);
    let mut index = Index::load(&path);
    let usable = |row: &Value| sources::read_runs(&json!({ "runs": [row] })).is_ok();
    let found = ended_runs::scan(&runs, &mut index, wanted, usable);
    if keep {
        if let Err(error) = index.save(&path) {
            // The next tick reads the records again, which is only slower.
            eprintln!("cannot store the ended runs: {}", error.kind());
        }
    }
    found
}

/// [`scan`], and unless `as_is` what the spawner's listing did on the way: each running record
/// is reconciled, which ends it when its supervisor has exited. `as_is` is for a tick that may
/// write nothing, and for records reconciled just before.
pub(super) fn settled(env: &Env, home: &Path, wanted: &Wanted, keep: bool, as_is: bool) -> Scan {
    let found = scan(env, home, wanted, keep);
    if as_is {
        return found;
    }
    // Reconciliation ends only a record that says running and has no end.
    let running: Vec<&str> = found
        .rows
        .iter()
        .filter(|row| row["status"] == "running" && row["ended"].is_null())
        .filter_map(|row| row["run_id"].as_str())
        .collect();
    if running.is_empty() {
        return found;
    }
    for run in running {
        let mut publisher = Command::new(publisher(env, home));
        publisher
            .envs(env)
            .env("PLANGRAPH_SPAWN_STATE", places::spawner_state(env, home))
            .args(["reconcile-supervisors", run]);
        // A record that could not be reconciled stays running and keeps its place.
        let _ = output_within(publisher, RECONCILE_CAP);
    }
    scan(env, home, wanted, keep)
}

/// The program that publishes run records, found as the spawner finds it.
fn publisher(env: &Env, home: &Path) -> PathBuf {
    if let Some(named) = env
        .get("PLANGRAPH_LIFECYCLE_PUBLISHER")
        .filter(|path| !path.is_empty())
    {
        return named.into();
    }
    env.get("PATH")
        .into_iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join("pg-spawnd"))
        .find(|file| file.is_file())
        .unwrap_or_else(|| home.join(".local/bin/pg-spawnd"))
}
