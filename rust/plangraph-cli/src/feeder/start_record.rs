//! The record of real starts: `starts.jsonl` in the feeder state, oldest row first. A `start`
//! row is written before the spawner is asked, a `result` row after it answered, and a
//! `withdrawn` row takes a start back when the spawner never ran. Status files of starts whose
//! rows age out of the record stay in `permitted-starts.txt`, so their writers stay permitted.

use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) const RECORD: &str = "starts.jsonl";
pub(crate) const PERMITTED: &str = "permitted-starts.txt";
const ROW_CAP: usize = 5000;
const HOUR: i64 = 3600;

/// The start record; `None` when it cannot be read as a whole.
pub(super) fn records(state: &Path) -> Option<Vec<Value>> {
    let text = match std::fs::read_to_string(state.join(RECORD)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    text.lines()
        .map(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .filter(|row| row["at"].is_i64() && row["event"].is_string())
        })
        .collect()
}

/// The starts of the hour before `now` that were not taken back.
fn last_hour(rows: &[Value], now: i64) -> Vec<&Value> {
    let mut starts: Vec<&Value> = Vec::new();
    for row in rows {
        match row["event"].as_str() {
            Some("start") => starts.push(row),
            Some("withdrawn") => {
                let taken = starts
                    .iter()
                    .rposition(|start| start["status_path"] == row["status_path"]);
                if let Some(taken) = taken {
                    starts.remove(taken);
                }
            }
            _ => {}
        }
    }
    starts.retain(|row| {
        row["at"]
            .as_i64()
            .is_some_and(|at| now.saturating_sub(at) < HOUR)
    });
    starts
}

/// Starts written down in the hour before `now`.
pub(super) fn starts_last_hour(rows: &[Value], now: i64) -> usize {
    last_hour(rows, now).len()
}

/// The estimated tokens of the last hour's starts whose run has not reported its own.
pub(super) fn outstanding_tokens(rows: &[Value], now: i64, reported: &BTreeSet<String>) -> u64 {
    let has_reported = |start: &Value| {
        rows.iter()
            .filter(|row| row["event"] == "result" && row["status_path"] == start["status_path"])
            .filter_map(|row| row["run_id"].as_str())
            .any(|run| reported.contains(run))
    };
    last_hour(rows, now)
        .into_iter()
        .filter(|start| !has_reported(start))
        .filter_map(|row| row["estimate_tokens"].as_u64())
        .fold(0, u64::saturating_add)
}

/// Keep the status files of start rows that are about to leave the record.
fn keep_permitted(state: &Path, leaving: &[Value]) -> std::io::Result<()> {
    let paths: String = leaving
        .iter()
        .filter(|row| row["event"] == "start")
        .filter_map(|row| row["status_path"].as_str())
        .map(|path| format!("{path}\n"))
        .collect();
    if paths.is_empty() {
        return Ok(());
    }
    let file = state.join(PERMITTED);
    let kept = match std::fs::read_to_string(&file) {
        Ok(kept) => kept,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    crate::atomic::write(&file, (kept + &paths).as_bytes())
}

/// Add one row. A repeated settlement keeps the result recorded after the most recent start.
/// The caller holds the feeder's tick lock.
pub(super) fn append(state: &Path, row: Value) -> Result<(), String> {
    let mut rows = records(state).ok_or("start_record_unreadable")?;
    if row["event"] == "result"
        && rows
            .iter()
            .rev()
            .find(|old| old["status_path"] == row["status_path"])
            .is_some_and(|old| old["event"] == "result")
    {
        return Ok(());
    }
    if row["event"] == "withdrawn"
        && !rows
            .iter()
            .rev()
            .find(|old| {
                old["status_path"] == row["status_path"]
                    && matches!(old["event"].as_str(), Some("start" | "withdrawn"))
            })
            .is_some_and(|old| old["event"] == "start")
    {
        return Ok(());
    }
    rows.push(row);
    let leaving: Vec<Value> = rows.drain(..rows.len().saturating_sub(ROW_CAP)).collect();
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    keep_permitted(state, &leaving)
        .and_then(|()| crate::atomic::write(&state.join(RECORD), text.as_bytes()))
        .map_err(|_| "start_record_unwritable".into())
}

/// Record a dispatch against the hourly budget under the tick lock.
pub(super) fn start(state: &Path, at: i64, status: &str, mut row: Value) -> Result<(), String> {
    row["at"] = json!(at);
    row["event"] = json!("start");
    row["status_path"] = json!(status);
    append(state, row)
}

/// Give back the hourly place for a dispatch that never reached the spawner.
pub(super) fn withdraw(state: &Path, at: i64, status: &str) -> Result<(), String> {
    append(
        state,
        json!({"at":at,"event":"withdrawn","status_path":status}),
    )
}

/// Match the estimated start cost to the run owner or record a definitive failure.
pub(super) fn result(
    state: &Path,
    at: i64,
    status: &str,
    answer: Result<&Value, &str>,
) -> Result<(), String> {
    let mut row = json!({"at":at,"event":"result","status_path":status});
    match answer {
        Ok(run) => {
            row["run_id"] = run["run_id"].clone();
            row["status"] = run["status"].clone();
        }
        Err(error) => row["error"] = json!(super::backoff::redacted(error)),
    }
    append(state, row)
}
