//! Read lifecycle evidence for a managed dispatch.
use super::{target, Pending};
use pg_worker_core::{
    hosts::HostRegistry,
    run::{
        record::{run_dir, valid_run_id},
        record_file::read_json,
    },
};
use serde_json::{json, Value};
use std::path::Path;

fn has_pid(value: &Value) -> bool {
    value.as_u64().is_some_and(|pid| pid != 0)
}

fn native_without_pid(record: &Value) -> bool {
    record["run_kind"] == "native-codex"
        && !has_pid(&record["pid"])
        && !has_pid(&record["remote_process"]["pid"])
}

/// After the known local owner dies, a delayed native child is fenced by its start guard.
pub(super) fn local_non_start(state: &Path, id: &str, pending: &Pending) -> bool {
    checked_run_receipts(state, id, pending.attempt.as_deref())
        .is_some_and(|records| !records.iter().any(launched))
}

/// Terminal lifecycle records cannot satisfy a later spawn.
pub(super) fn terminal(record: &Value) -> bool {
    if record["pending_replacement"] == true {
        return false;
    }
    if let Some(seats) = record["seats"].as_array() {
        return !seats.is_empty() && seats.iter().all(terminal);
    }
    matches!(
        record["status"].as_str(),
        Some("completed" | "failed" | "cancelled" | "refused" | "killed" | "stopped")
    )
}

/// A local native record without a PID is still waiting for process creation.
pub(super) fn launched(record: &Value) -> bool {
    !native_without_pid(record) || record["overflow_remote"] == true
}

/// Resolve a receipt from this exact attempt, including legacy settled receipts.
pub(super) fn origin_run(state: &Path, id: &str, prior: &Value) -> Option<Value> {
    if prior["run_id"].is_string() {
        return replay(state, prior);
    }
    let mut records = run_receipts(state, id, prior["attempt"].as_str()).filter(launched);
    let first = records.next()?;
    let record = if terminal(&first) {
        records.find(|record| !terminal(record)).unwrap_or(first)
    } else {
        first
    };
    with_group(state, record)
}

/// Load all current seats when a run belongs to a review group.
pub(super) fn with_group(state: &Path, record: Value) -> Option<Value> {
    let group = &record["plan"]["seat_coverage"][0]["seat_group"];
    if group.is_string() {
        replay(
            state,
            &json!({"run_id": record["run_id"], "seat_group": group}),
        )
    } else {
        Some(record)
    }
}

/// Reconcile an uncertain delivery only against the exact target attempt.
pub(super) fn recover_remote(
    registry: &HostRegistry,
    id: &str,
    prior: &Value,
    origin: &Value,
) -> Option<Option<Value>> {
    if prior["local"] != false || prior["dispatched"] != true {
        return None;
    }
    let host = registry.resolve(prior["target"].as_str()?)?;
    let attempt = prior["attempt"].as_str()?;
    match target::query(host, attempt)? {
        target::Answer::Absent if origin.is_null() || origin["acknowledged_unknown"] == true => {
            Some(None)
        }
        target::Answer::Absent => None,
        target::Answer::Run(record) if terminal(&record) => Some(None),
        // An open group is replayed from its validated origin envelope, if one exists.
        target::Answer::Run(record) if record["seat_group"].is_string() => None,
        target::Answer::Run(mut record) => {
            record["host"] = json!(host.id);
            record["overflow_remote"] = json!(true);
            record["placement"] = origin
                .get("placement")
                .cloned()
                .unwrap_or_else(|| json!({"host": host.id, "reason": "recovered remote dispatch"}));
            record["placement"]["reservation_id"] = json!(id);
            record["placement"]["reservation_attempt"] = json!(attempt);
            Some(Some(json!({"receipt": record})))
        }
        target::Answer::Uncertain => None,
    }
}

/// Find origin records carrying this run's exact placement ID.
pub(super) fn run_receipts<'a>(
    state: &Path,
    id: &'a str,
    attempt: Option<&'a str>,
) -> impl Iterator<Item = Value> + 'a {
    crate::records::run_record_paths(state)
        .filter_map(|path| read_json(&path).ok())
        .filter(move |record| matches_attempt(record, id, attempt))
}

/// A directory or record read failure cannot prove absence of a local launch.
fn checked_run_receipts(state: &Path, id: &str, attempt: Option<&str>) -> Option<Vec<Value>> {
    let mut records = Vec::new();
    for path in crate::records::ownership_paths(state).ok()? {
        match read_json(&path.ok()?) {
            Ok(record) if matches_attempt(&record, id, attempt) => records.push(record),
            Ok(_) | Err(pg_worker_core::run::record_file::ReadError::Missing) => {}
            Err(pg_worker_core::run::record_file::ReadError::Invalid) => return None,
        }
    }
    Some(records)
}

/// Join an origin record to its exact dispatch generation.
fn matches_attempt(record: &Value, id: &str, attempt: Option<&str>) -> bool {
    record["placement"]["reservation_id"] == id
        && record["placement"]["reservation_attempt"].as_str() == attempt
        && record["run_id"].as_str().is_some_and(valid_run_id)
}

/// Load the published run or the current members of its original review group.
pub(super) fn replay(state: &Path, receipt: &Value) -> Option<Value> {
    let read_run = |id: &str| {
        let path = run_dir(state, id).ok()?.join("record.json");
        let run = read_json(&path).ok()?;
        (run["run_id"] == id).then_some(run)
    };
    let id = receipt["run_id"].as_str()?;
    let Some(group) = receipt["seat_group"].as_str() else {
        return read_run(id);
    };
    let suffix = group.strip_prefix("seats-")?;
    if suffix.len() != 32 || !suffix.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let path = state.join("seat-groups").join(format!("{group}.json"));
    let mut receipt = read_json(&path).ok()?;
    let ids = receipt["runs"].as_array()?;
    if receipt["seat_group"] != group
        || !(ids.iter().any(|value| value == id) || receipt["replaced_run"] == id)
    {
        return None;
    }
    let runs = ids
        .iter()
        .map(|id| read_run(id.as_str()?))
        .collect::<Option<Vec<_>>>()?;
    receipt["seats"] = json!(runs);
    Some(receipt)
}
