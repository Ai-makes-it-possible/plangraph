//! The writer places of this computer, counted again right before a start. A list that is partial
//! or cannot be read counts as a full computer.

use super::adapters::{output_within, spawner_listing};
use super::{lanes, same_host, sources, Env, Policy};
use serde_json::Value;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The spawner's records of this host are read once more before each start.
const LISTING_CAP: Duration = Duration::from_secs(20);
/// The lock under which the spawner counts its writer places and admits a native writer.
const ADMISSION_LOCK: &str = "native-writer-admission.lock";

/// The spawner state directory, as the spawner resolves it from this environment.
pub(super) fn spawner_state(env: &Env, home: &Path) -> PathBuf {
    env.get("PLANGRAPH_SPAWN_STATE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env.get("XDG_STATE_HOME")
                .filter(|path| !path.is_empty())
                .map(|path| Path::new(path).join("plangraph"))
        })
        .unwrap_or_else(|| home.join(".local/state/plangraph"))
}

/// Hold the spawner's admission lock while the places are counted; `None` while another start
/// holds it or it cannot be taken. The lock is given back before the spawner runs, which takes
/// it itself.
pub(super) fn admission_lock(
    env: &Env,
    home: &Path,
) -> Option<pg_worker_core::lockfile::LockGuard> {
    let state = spawner_state(env, home);
    let mut create = std::fs::DirBuilder::new();
    create.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut create, 0o700);
    create.create(&state).ok()?;
    pg_worker_core::lockfile::lock_private(&state.join(ADMISSION_LOCK), Duration::ZERO).ok()
}

/// Whether `path` holds something other than one whole JSON value. A file that is gone does not.
fn torn(path: &Path) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).is_err(),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// Whether any of the files `pick` names in `dir` cannot be read; an unreadable `dir` counts.
fn any_torn(dir: &Path, pick: impl Fn(PathBuf) -> Option<PathBuf>) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries
            .any(|entry| entry.map_or(true, |entry| pick(entry.path()).is_some_and(|p| torn(&p)))),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// Whether a run record or a launcher session record of this computer cannot be read. The
/// spawner's listing and the lane reader leave such a record out without saying so.
pub(super) fn records_unreadable(env: &Env, home: &Path) -> bool {
    let runs = spawner_state(env, home).join("runs");
    any_torn(&runs, |run| run.is_dir().then(|| run.join("record.json")))
        || any_torn(&lanes::sessions_dir(home, env), |path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
                .then_some(path)
        })
}

/// Writers of one computer at one moment, as ids and whether each gave its place back.
pub(super) struct Writers {
    pub(super) listed: BTreeMap<String, bool>,
}

/// Read the writers of `computer` now: the launcher's sessions, then the spawner's records,
/// which hold a launch before its session is published. The sessions of `counted` writers are
/// not read again.
pub(super) fn writers(
    counted: &BTreeSet<String>,
    env: &Env,
    home: &Path,
    repo: &Path,
    computer: &str,
    names: &Policy,
) -> Result<Writers, String> {
    let here = |host: &str| same_host(host, computer, names);
    let roster_failed = Cell::new(false);
    let roster = || {
        let rows = lanes::claude_roster(env).ok().flatten();
        roster_failed.set(rows.is_none());
        rows
    };
    let lanes = lanes::live_lane_runs(&lanes::Evidence {
        sessions: &lanes::sessions_dir(home, env),
        jobs: &lanes::jobs_dir(home, env),
        now: std::time::SystemTime::now(),
        listed: counted,
        roster: &roster,
        pid_alive: &lanes::pid_alive,
        state_fresh: lanes::STATE_FRESH,
    });
    let mut listing = spawner_listing(env, repo);
    listing.arg("--local");
    let runs = sources::read_runs(&output_within(listing, LISTING_CAP)?)?;
    if roster_failed.get() || records_unreadable(env, home) {
        return Err("writer records unreadable".into());
    }
    if runs.iter().any(|run| run.status == "unknown") {
        return Err("the spawner does not know the state of every run".into());
    }
    let mut listed: BTreeMap<String, bool> = lanes
        .iter()
        .filter(|row| row["host"].as_str().is_some_and(here))
        .filter_map(|row| row["run_id"].as_str().map(|id| (id.to_owned(), false)))
        .collect();
    // The spawner's row decides for a run it lists: an ended one's open session holds no place.
    listed.retain(|id, _| runs.iter().all(|run| run.run_id != *id));
    listed.extend(
        runs.into_iter()
            .filter(|run| run.writer())
            .filter(|run| run.host.is_empty() || here(&run.host))
            .map(|run| (run.run_id, run.writer_place_released)),
    );
    Ok(Writers { listed })
}

#[cfg(all(test, unix))]
mod tests;
