//! Import chain steps only through a matching local binding and the existing receipt validator.
use crate::run_owner_client::{older, owner_label, same_generation, Owner};
use pg_spawnd::record_file::{read_json, ReadError};
use pg_worker_core::run::{
    chain_record, lifecycle, record::run_dir, review_signal::is_origin_copy,
};
use serde_json::Value;
use std::{collections::BTreeSet, io, path::Path, time::Instant};

/// Check a historical writer row against newer observations before trusting its chain.
fn superseded(row: &Value, run: &str, owner: &Owner, forward: &[Value]) -> bool {
    owner
        .runs
        .get(run)
        .into_iter()
        .chain(forward.iter().filter(|candidate| {
            candidate["run_id"] == run
                && !is_origin_copy(candidate)
                && candidate["status"]
                    .as_str()
                    .is_some_and(|status| !status.is_empty())
        }))
        .any(|latest| {
            older(row, latest)
                || latest["generation"].as_u64().is_some_and(|generation| {
                    row["generation"]
                        .as_u64()
                        .is_none_or(|seen| seen < generation)
                })
        })
}

/// Import authorised files, or retain a cursor position for a missing writer origin.
pub(super) fn import_row(
    state: &Path,
    host: &str,
    row: &Value,
    observed: (&Owner, &[Value]),
    replay: Option<Instant>,
) -> Result<bool, String> {
    let Some(files) = row["chain"].as_object().filter(|files| !files.is_empty()) else {
        return Ok(false);
    };
    let Some(run) = row["run_id"].as_str() else {
        return Ok(false);
    };
    let Ok(dir) = run_dir(state, run) else {
        return Ok(false);
    };
    let controller = is_origin_copy(row);
    if replay.is_some() && controller {
        return Ok(false);
    }
    let stale = !controller && superseded(row, run, observed.0, observed.1);
    let path = dir.join("record.json");
    let local = match read_json(&path) {
        Ok(local) => local,
        Err(ReadError::Missing) => {
            return Ok(!controller
                && !stale
                && row["status"]
                    .as_str()
                    .is_some_and(|status| !status.is_empty()))
        }
        Err(ReadError::Invalid) => return Err(format!("{run}: unreadable local run record")),
    };
    let import = |local: &Value| -> io::Result<()> {
        if local["run_id"] != run
            || local["host"].as_str().is_none_or(str::is_empty)
            || local["status"].as_str().is_none_or(str::is_empty)
        {
            return Err(io::Error::other("invalid local run identity"));
        }
        let authorised = if controller {
            !is_origin_copy(local)
                && row["host"].is_string()
                && row["host"] == local["host"]
                && is_controller(host)
        } else {
            is_origin_copy(local)
                && !stale
                && same_generation(row, local)
                && !older(row, local)
                && (replay.is_none() || same_replay_binding(row, local))
                && owner_label(local, &BTreeSet::from([host.into()])).is_some()
        };
        if authorised {
            for (file, data) in files {
                if replay.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(io::Error::other("chain replay budget elapsed"));
                }
                chain_record::import(state, run, host, file, data, controller)
                    .map_err(|error| io::Error::other(format!("{file}: {error}")))?;
            }
        }
        Ok(())
    };
    if replay.is_some() {
        // Registration and round changes publish under the journal lock.
        lifecycle::try_inspect(state, &path, import).map(|_| ())
    } else {
        import(&local)
    }
    .map_err(|error| format!("{run}: {error}"))?;
    Ok(false)
}

/// Replay requires an exact generation, or the start of the registered legacy round.
fn same_replay_binding(row: &Value, local: &Value) -> bool {
    row["generation"] == local["generation"]
        && (!local["generation"].is_null()
            || local["started"]
                .as_f64()
                .is_some_and(|started| row["started"].as_f64() == Some(started)))
        && (local["role"].is_null() || local["role"] == row["role"])
        && (local["run_kind"].is_null() || local["run_kind"] == row["run_kind"])
}

/// Queue and outcome evidence comes from the unique configured orchestration computer.
fn is_controller(host: &str) -> bool {
    crate::worker_liveness::registry().is_ok_and(|registry| {
        let mut controllers = registry
            .hosts
            .iter()
            .filter(|entry| entry.orchestration_only);
        controllers.next().is_some_and(|controller| {
            controllers.next().is_none()
                && registry
                    .resolve(host)
                    .is_some_and(|entry| entry.id == controller.id)
        })
    })
}
