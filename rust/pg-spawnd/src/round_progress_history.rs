//! Read the immutable run identities and counted history for a single batch ledger.
use super::{refused, INITIAL};
use crate::errors::ToolError;
use pg_spawnd::record_file::{read_json, ReadError};
use pg_worker_core::run::record::valid_run_id;
use serde_json::{json, Value};
use std::path::Path;

pub(crate) fn ledger_identity(value: &Value) -> Option<&str> {
    value["batch_key"]
        .as_str()
        .or_else(|| value["item_key"].as_str())
}

/// A terminal status with surviving processes still owns the batch.
pub(crate) fn released(record: &Value) -> bool {
    pg_worker_core::run_finished(record).unwrap_or(false)
}

pub(crate) fn batch_runs(state: &Path, batch: &str) -> Result<Vec<Value>, ToolError> {
    let mut runs = Vec::new();
    match std::fs::read_dir(state.join("runs")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|_| refused("round_history_unavailable"))?;
                let name = entry.file_name();
                let Some(id) = name.to_str().filter(|s| s.starts_with("run-")) else {
                    continue;
                };
                // The ledger uses saved evidence and never refreshes a remote receipt.
                let record = match read_json(&entry.path().join("record.json")) {
                    Ok(record) if valid_run_id(id) && record.is_object() => record,
                    Err(ReadError::Missing) => continue,
                    _ => return Err(refused("round_history_unavailable")),
                };
                if record["role"] == "implement"
                    && ledger_identity(&record) == Some(batch)
                    && !(record["round_void"] == true
                        && released(&record)
                        && record["status"] != "completed"
                        && !crate::native_writer_host::unresolved_batch_reader(state, &record))
                    && !matches!(record["status"].as_str(), Some("dry_run" | "refused"))
                {
                    if (record["round_cause"] == INITIAL || record["writer_round"].is_u64())
                        && record["run_id"] != id
                    {
                        return Err(refused("round_history_unavailable"));
                    }
                    runs.push(record);
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(refused("round_history_unavailable")),
    }
    Ok(runs)
}

/// Read both standalone fixes and fix turns durably owned by a native run.
///
/// A native run admitted as fix round N has no standalone verdict file. Its first saved internal
/// review (turn N+1) is the review of its own work, so that turn is folded into the run's entry
/// and later turns shift down by one: the run and its turns count once. A run without saved turns
/// stays a plain entry and is judged by its verdict file.
pub(super) fn numbered_rounds(
    runs: impl IntoIterator<Item = Value>,
) -> Result<Vec<Value>, ToolError> {
    let mut rounds = Vec::new();
    for mut run in runs {
        let mut turns = Vec::new();
        if let Some(native) = run.get("native_fix_rounds") {
            let native = native
                .as_array()
                .filter(|_| run["run_kind"] == "native-codex")
                .ok_or_else(|| refused("round_history_invalid"))?;
            for mut turn in native.iter().cloned() {
                if turn["writer_round"]
                    .as_u64()
                    .is_none_or(|number| number == 0)
                {
                    return Err(refused("round_history_invalid"));
                }
                for field in [
                    "run_id",
                    "round_item_key",
                    "round_pr",
                    "round_escalation",
                    "status",
                    "ended",
                    "survivors",
                ] {
                    if let Some(value) = run.get(field) {
                        turn[field] = value.clone();
                    }
                }
                turn["native_round"] = Value::Bool(true);
                turns.push(turn);
            }
        }
        if let (Some(number), false) = (run["writer_round"].as_u64(), turns.is_empty()) {
            turns.sort_by_key(|t| t["writer_round"].as_u64().unwrap());
            if turns[0]["writer_round"] != number + 1 {
                return Err(refused("round_history_invalid"));
            }
            let first = turns.remove(0);
            for field in [
                "round_blockers",
                "round_failing_checks",
                "round_high_files",
                "round_output",
                "head",
            ] {
                run[field] = first[field].clone();
            }
            // The folded round is the first turn: its cause says whether a review stands behind it.
            if !first["round_cause"].is_null() {
                run["round_cause"] = first["round_cause"].clone();
            }
            run["native_round"] = Value::Bool(true);
            for turn in &mut turns {
                turn["writer_round"] = json!(turn["writer_round"].as_u64().unwrap() - 1);
            }
            run.as_object_mut().unwrap().remove("native_fix_rounds");
            rounds.push(run);
        } else if run["writer_round"].is_u64() {
            rounds.push(run);
        }
        rounds.extend(turns);
    }
    rounds.sort_by_key(|r| r["writer_round"].as_u64().unwrap());
    Ok(rounds)
}

/// Counted fix rounds of a ledger, ordered by round.
pub(crate) fn round_history(state: &Path, batch: &str) -> Result<Vec<Value>, ToolError> {
    numbered_rounds(batch_runs(state, batch)?)
}

pub(crate) fn recorded_item(record: &Value) -> Option<&str> {
    record["round_item_key"]
        .as_str()
        .or_else(|| record["item_key"].as_str())
}
