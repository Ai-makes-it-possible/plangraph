//! Whether a session row is live, as `resume-digest` asks it (the restart lifecycle of
//! `pg-spawnd` applies the same rule in its own `row_is_live`), and which launch record of a
//! role is the newest, for `resume-digest` and `pg-spawnd` alike.

use serde_json::Value;

/// One definition of "this `claude agents --json` row is a live session" (the fleet's
/// `fleet_hosts.is_live_row`): an interactive row carries `status` and needs a live process;
/// a background row carries `state` only, and the daemon keeps its record after the worker
/// died, so it is live only when the daemon roster has a running worker for it. `workers` is
/// the daemon roster's worker map; `start_of` reads the start time of a process id.
pub fn row_is_live(row: &Value, workers: &Value, start_of: &dyn Fn(i64) -> Option<String>) -> bool {
    if row["status"].as_str().is_some_and(|s| !s.is_empty()) {
        return row["state"] != "done" && worker_is_live(row, workers, start_of);
    }
    if !matches!(row["state"].as_str(), Some("working" | "blocked")) {
        return false;
    }
    worker_is_live(row, workers, start_of)
}

/// Verify a session's process identity against the daemon roster or its interactive row.
fn worker_is_live(row: &Value, workers: &Value, start_of: &dyn Fn(i64) -> Option<String>) -> bool {
    let by_id = row["id"].as_str().and_then(|id| workers.get(id));
    let worker = by_id.or_else(|| {
        let sid = row["sessionId"].as_str()?;
        workers
            .as_object()?
            .values()
            .find(|w| w["sessionId"] == sid)
    });
    let process = match worker {
        Some(worker) => worker,
        None if row["status"]
            .as_str()
            .is_some_and(|status| !status.is_empty()) =>
        {
            row
        }
        None => return false,
    };
    let Some(pid) = process["pid"].as_i64().filter(|pid| *pid > 0) else {
        return false;
    };
    match (start_of(pid), process["procStart"].as_str()) {
        (None, _) => false,
        (Some(_), None | Some("")) => true,
        (Some(found), Some(recorded)) => found == recorded,
    }
}

/// Whether a `/proc/<pid>/stat` line is of a process that has exited and only waits to be
/// reaped.
pub fn exited_stat(stat: &str) -> bool {
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .is_some_and(|state| matches!(state, "Z" | "X"))
}

/// A role's launch record, or its `.pending.json` twin when that is the later launch: ordered
/// by the record's own `seq`, then `ts` (the pending one wins a tie); by file time only when
/// either record carries neither. A start that no one promoted yet is still the newest launch.
pub fn newest_launch_record(
    record: &std::path::Path,
    load: &dyn Fn(&std::path::Path) -> Option<Value>,
) -> Option<Value> {
    let pending_path = record.with_extension("pending.json");
    let pending = load(&pending_path).filter(Value::is_object);
    let saved = load(record);
    let (Some(pending), Some(saved)) = (pending.clone(), saved.clone()) else {
        return pending.or(saved);
    };
    let order = |doc: &Value| Some((doc["seq"].as_u64()?, doc["ts"].as_u64().unwrap_or(0)));
    let pending_wins = match (order(&pending), order(&saved)) {
        (Some(p), Some(r)) => p >= r,
        _ => {
            let modified =
                |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            modified(&pending_path) > modified(record)
        }
    };
    Some(if pending_wins { pending } else { saved })
}

/// Field 22 of a `/proc/<pid>/stat` line, the process start time the daemon roster records.
pub fn start_time_of(stat: &str) -> Option<String> {
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_whitespace().nth(19).map(str::to_owned)
}
