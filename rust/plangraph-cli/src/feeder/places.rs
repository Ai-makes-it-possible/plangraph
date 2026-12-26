//! The writer places of this computer, counted again right before a start. A list that is partial
//! or cannot be read counts as a full computer.

use super::adapters::{output_within, spawner_listing};
use super::{lanes, records, same_host, sources, Env, Policy, Run};
use pg_worker_core::run::ended_runs::Wanted;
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

/// Why `path` holds no session record with the fields its readers need. A file that is gone
/// is no fault.
fn torn(path: &Path) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(row) if whole_session(&row) => None,
            Ok(_) => Some("incomplete".into()),
            Err(_) => Some("invalid_json".into()),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => Some(error.kind().to_string()),
    }
}

/// Name the unreadable launcher session file without printing its absolute path or contents.
fn unreadable_session(env: &Env, home: &Path) -> Option<String> {
    let directory_error = |error: std::io::Error| {
        format!(
            "launcher session directory launch/sessions: {}",
            error.kind()
        )
    };
    let entries = match std::fs::read_dir(lanes::sessions_dir(home, env)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(error) => return Some(directory_error(error)),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => return Some(directory_error(error)),
        };
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            if let Some(kind) = torn(&path) {
                let name = pg_worker_core::redact::redact(&entry.file_name().to_string_lossy());
                return Some(format!("launcher session record {name:?}: {kind}"));
            }
        }
    }
    None
}

/// The source that cannot be read among the run records and launcher session records of this
/// computer, if any.
pub(super) fn records_unreadable(env: &Env, home: &Path) -> Option<String> {
    let runs = records::scan(env, home, &Wanted::default(), false);
    runs.unreadable
        .map(|bad| bad.to_string())
        .or_else(|| unreadable_session(env, home))
}

/// One row of this computer's run listing.
pub(crate) struct ListedRun {
    pub run: Run,
    pub row: Value,
    /// From the spawner's records; else a launcher session that they do not list.
    pub spawned: bool,
}

/// Which records of this computer a listing gives.
#[derive(Clone, Copy)]
pub(crate) enum Records {
    /// Every record, by the spawner's own listing: the census asks when runs last ran.
    All,
    /// Those that can still hold a place. `keep` stores which records have ended.
    Open { keep: bool },
}

/// Read every run row of this computer now: the launcher's sessions that the spawner does not
/// list, then the spawner's records, which hold a launch before its session is published. A list
/// that is partial or cannot be read is an error that names what could not be read.
pub(crate) fn local_rows(
    env: &Env,
    home: &Path,
    repo: &Path,
    read_only: bool,
    records: Records,
) -> Result<Vec<ListedRun>, String> {
    let roster_failure = Cell::new(None);
    let roster = || match lanes::claude_roster(env) {
        Ok(Some(rows)) => Some(rows),
        Ok(None) => {
            roster_failure.set(Some("claude agents --json --all: unreadable"));
            None
        }
        Err(_) => {
            roster_failure.set(Some("claude agents --json --all: tick_deadline"));
            None
        }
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
    let (mut listing, _empty) = match records {
        Records::All => (spawner_listing(env, repo), None),
        Records::Open { .. } => {
            let (listing, empty) = records::others(env, repo)?;
            (listing, Some(empty))
        }
    };
    listing.arg("--local");
    let listing_failed = |error| format!("plangraph.spawner.cli ps --local: {error}");
    let _read_only = match read_only {
        true => super::read_only_ssh::apply(&mut listing, env).map_err(listing_failed)?,
        false => None,
    };
    let mut listing = output_within(listing, LISTING_CAP).map_err(listing_failed)?;
    let mut ended = BTreeSet::new();
    let unreadable = match records {
        Records::All => records_unreadable(env, home),
        Records::Open { keep } => {
            let own = records::settled(env, home, &Wanted::default(), keep, read_only);
            let ids: BTreeSet<&str> = own.rows.iter().filter_map(run_id).collect();
            let rows = listing["runs"]
                .as_array_mut()
                .ok_or_else(|| listing_failed("missing runs".into()))?;
            rows.retain(|row| run_id(row).is_none_or(|id| !ids.contains(id)));
            rows.splice(0..0, own.rows.iter().cloned());
            ended = own.ids;
            let bad = own.unreadable.map(|bad| bad.to_string());
            bad.or_else(|| unreadable_session(env, home))
        }
    };
    lanes::mark_lane_cards(&mut listing, &lanes::lane_cards(&sessions));
    let runs = sources::read_runs(&listing).map_err(listing_failed)?;
    if let Some(error) = roster_failure.get() {
        return Err(error.into());
    }
    if let Some(source) = unreadable {
        return Err(source);
    }
    if let Some(run) = runs.iter().find(|run| run.status == "unknown") {
        let id = &run.run_id;
        return Err(format!("run {id}: the spawner does not know its state"));
    }
    let rows = listing["runs"]
        .as_array()
        .ok_or_else(|| listing_failed("missing runs".into()))?;
    if !rows.iter().all(whole_run) {
        return Err(listing_failed("a run without its id or state".into()));
    }
    // The spawner's row decides for a run it lists: an ended one's open session holds no place.
    let mut listed: BTreeSet<&str> = runs.iter().map(|run| run.run_id.as_str()).collect();
    listed.extend(ended.iter().map(String::as_str));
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

fn run_id(row: &Value) -> Option<&str> {
    row["run_id"].as_str()
}

/// Read every writer of `computer` now. A writer that gave its place back is listed with that
/// mark. The rows are those of a run listing, each with its host.
pub(super) fn writers(
    env: &Env,
    home: &Path,
    repo: &Path,
    (computer, names): (&str, &Policy),
    read_only: bool,
    keep: bool,
) -> Result<Vec<Value>, String> {
    let mut here = BTreeMap::new();
    for ListedRun {
        run,
        mut row,
        spawned,
    } in local_rows(env, home, repo, read_only, Records::Open { keep })?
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
