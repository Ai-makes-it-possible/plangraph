//! The writer places of this computer, counted again right before a start. A list that is partial
//! or cannot be read counts as a full computer.

use super::adapters::{output_within, spawner_listing};
use super::{lanes, same_host, sources, Env, Policy, Run};
use serde_json::{json, Value};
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

fn text(row: &Value, name: &str) -> bool {
    row[name].as_str().is_some_and(|value| !value.is_empty())
}

/// Without its id the spawner's listing leaves a run out; without its state it says nothing.
fn whole_run(row: &Value) -> bool {
    text(row, "run_id") && text(row, "status")
}

/// The lane reader leaves out a writer session without its name or its host.
fn whole_session(row: &Value) -> bool {
    match row["name"].as_str().or_else(|| row["role"].as_str()) {
        Some("writer") => ["name", "session_name", "host"]
            .iter()
            .all(|name| text(row, name)),
        Some(role) => !role.is_empty(),
        None => false,
    }
}

/// Whether `path` holds something other than one JSON record with the fields its readers need.
/// A file that is gone does not.
fn torn(path: &Path, whole: fn(&Value) -> bool) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => !serde_json::from_slice::<Value>(&bytes).is_ok_and(|row| whole(&row)),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// Whether any of the files `pick` names in `dir` cannot be read; an unreadable `dir` counts.
fn any_torn(
    dir: &Path,
    whole: fn(&Value) -> bool,
    pick: impl Fn(PathBuf) -> Option<PathBuf>,
) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.any(|entry| {
            entry.map_or(true, |entry| {
                pick(entry.path()).is_some_and(|path| torn(&path, whole))
            })
        }),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// Whether a run record or a launcher session record of this computer cannot be read. The
/// spawner's listing and the lane reader leave such a record out without saying so.
pub(super) fn records_unreadable(env: &Env, home: &Path) -> bool {
    let runs = spawner_state(env, home).join("runs");
    let record = |run: PathBuf| run.is_dir().then(|| run.join("record.json"));
    let session = |path: PathBuf| {
        path.extension()
            .is_some_and(|extension| extension == "json")
            .then_some(path)
    };
    any_torn(&runs, whole_run, record)
        || any_torn(&lanes::sessions_dir(home, env), whole_session, session)
}

/// One row of this computer's run listing.
pub(crate) struct ListedRun {
    pub run: Run,
    pub row: Value,
    /// From the spawner's records; else a launcher session that they do not list.
    pub spawned: bool,
}

/// Read every run row of this computer now: the launcher's sessions that the spawner does not
/// list, then the spawner's records, which hold a launch before its session is published. A list
/// that is partial or cannot be read is an error.
pub(crate) fn local_rows(
    env: &Env,
    home: &Path,
    repo: &Path,
    read_only: bool,
) -> Result<Vec<ListedRun>, String> {
    let roster_failed = Cell::new(false);
    let roster = || {
        let rows = lanes::claude_roster(env).ok().flatten();
        roster_failed.set(rows.is_none());
        rows
    };
    let sessions = lanes::sessions_dir(home, env);
    let lanes = lanes::live_lane_runs(&lanes::Evidence {
        sessions: &sessions,
        jobs: &lanes::jobs_dir(home, env),
        now: std::time::SystemTime::now(),
        listed: &BTreeSet::new(),
        roster: &roster,
        pid_alive: &lanes::pid_alive,
        state_fresh: lanes::STATE_FRESH,
    });
    let mut listing = spawner_listing(env, repo);
    listing.arg("--local");
    let _read_only = match read_only {
        true => super::read_only_ssh::apply(&mut listing, env)?,
        false => None,
    };
    let mut listing = output_within(listing, LISTING_CAP)?;
    lanes::mark_lane_cards(&mut listing, &lanes::lane_cards(&sessions));
    let runs = sources::read_runs(&listing)?;
    if roster_failed.get() || records_unreadable(env, home) {
        return Err("writer records unreadable".into());
    }
    if runs.iter().any(|run| run.status == "unknown") {
        return Err("the spawner does not know the state of every run".into());
    }
    let rows = listing["runs"].as_array().ok_or("ps missing runs")?;
    if !rows.iter().all(whole_run) {
        return Err("the spawner lists a run without its id or state".into());
    }
    // The spawner's row decides for a run it lists: an ended one's open session holds no place.
    let listed: BTreeSet<&str> = runs.iter().map(|run| run.run_id.as_str()).collect();
    let unlisted = lanes
        .into_iter()
        .filter(|row| {
            row["run_id"]
                .as_str()
                .is_some_and(|id| !listed.contains(id))
        })
        .collect::<Vec<_>>();
    let lane_runs = sources::read_runs(&json!({ "runs": unlisted.clone() }))?;
    let spawned = runs.into_iter().zip(rows.iter().cloned());
    Ok(lane_runs
        .into_iter()
        .zip(unlisted)
        .map(|(run, row)| ListedRun {
            run,
            row,
            spawned: false,
        })
        .chain(spawned.map(|(run, row)| ListedRun {
            run,
            row,
            spawned: true,
        }))
        .collect())
}

/// Read every writer of `computer` now. A writer that gave its place back is listed with that
/// mark. The rows are those of a run listing, each with its host.
pub(super) fn writers(
    env: &Env,
    home: &Path,
    repo: &Path,
    (computer, names): (&str, &Policy),
    read_only: bool,
) -> Result<Vec<Value>, String> {
    let mut here = BTreeMap::new();
    for ListedRun {
        run,
        mut row,
        spawned,
    } in local_rows(env, home, repo, read_only)?
    {
        // An open writer session holds a place whatever its row says.
        if spawned && !run.writer() {
            continue;
        }
        if run.host.is_empty() {
            row["host"] = json!(computer);
        }
        here.insert(run.run_id, row);
    }
    Ok(here
        .into_values()
        .filter(|row| same_host(row["host"].as_str().unwrap_or_default(), computer, names))
        .collect())
}

#[cfg(all(test, unix))]
mod tests;
