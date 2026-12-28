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

struct Booking<'a> {
    start: &'a Value,
    result: Option<&'a Value>,
}

/// Match a named withdrawal to its own attempt and a legacy withdrawal to its path.
fn matches_withdrawal(start: &Value, row: &Value) -> bool {
    start["status_path"] == row["status_path"]
        && (row["pick_attempt"].is_null() || start["pick_attempt"] == row["pick_attempt"])
}

/// The starts of the hour before `now` and the result belonging to each attempt.
fn last_hour(rows: &[Value], now: i64) -> Vec<Booking<'_>> {
    let mut starts: Vec<Booking<'_>> = Vec::new();
    for row in rows {
        let matching = |booking: &Booking<'_>| booking.start["status_path"] == row["status_path"];
        match row["event"].as_str() {
            Some("start") => starts.push(Booking {
                start: row,
                result: None,
            }),
            Some("result") => {
                if let Some(start) = starts.iter_mut().rev().find(|booking| matching(booking)) {
                    start.result = Some(row);
                }
            }
            Some("withdrawn") => {
                let taken = starts
                    .iter()
                    .rposition(|booking| matches_withdrawal(booking.start, row));
                if let Some(taken) = taken {
                    starts.remove(taken);
                }
            }
            _ => {}
        }
    }
    starts.retain(|booking| {
        booking.start["at"]
            .as_i64()
            .is_some_and(|at| now.saturating_sub(at) < HOUR)
    });
    starts
}

/// Starts written down in the hour before `now`.
pub(super) fn starts_last_hour(rows: &[Value], now: i64) -> usize {
    last_hour(rows, now).len()
}

/// Estimate the last hour's unreported starts, excluding verified unstarted dispatches.
pub(super) fn outstanding_tokens(rows: &[Value], now: i64, reported: &BTreeSet<String>) -> u64 {
    last_hour(rows, now)
        .into_iter()
        .filter(|booking| {
            !booking.result.is_some_and(|row| {
                row["supervisor_unstarted"] == true
                    || row["run_id"]
                        .as_str()
                        .is_some_and(|run| reported.contains(run))
            })
        })
        .filter_map(|booking| booking.start["estimate_tokens"].as_u64())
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
    if row["event"] == "result" {
        if let Some(last) = rows
            .iter()
            .rposition(|old| old["status_path"] == row["status_path"])
            .filter(|&last| rows[last]["event"] == "result")
        {
            if row["supervisor_unstarted"] == true
                && rows[last]["run_id"].is_null()
                && (rows[last]["supervisor_unstarted"] != true || row["run_id"].is_string())
            {
                // A replay can finish a result written by an older feeder before it saved the receipt.
                rows[last] = row;
            } else {
                return Ok(());
            }
            return save(state, rows);
        }
    }
    if row["event"] == "withdrawn"
        && !rows
            .iter()
            .rev()
            .find(|old| {
                matches_withdrawal(old, &row)
                    && matches!(old["event"].as_str(), Some("start" | "withdrawn"))
            })
            .is_some_and(|old| old["event"] == "start")
    {
        return Ok(());
    }
    rows.push(row);
    save(state, rows)
}

/// Atomically replace the journal and retain permissions for starts aging out of it.
fn save(state: &Path, mut rows: Vec<Value>) -> Result<(), String> {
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

/// Withdraw only the booking made for the prepared pick's attempt.
pub(super) fn withdraw_pick(
    state: &Path,
    at: i64,
    status: &str,
    attempt: u64,
) -> Result<(), String> {
    append(
        state,
        json!({"at":at,"event":"withdrawn","status_path":status,"pick_attempt":attempt}),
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

/// Keep the hourly dispatch record and release its token booking after owner verification.
pub(super) fn verified_unstarted(
    state: &Path,
    at: i64,
    status: &str,
    run: Option<&str>,
    error: &str,
) -> Result<(), String> {
    append(
        state,
        json!({"at":at,"event":"result","status_path":status,"run_id":run,
        "error":super::backoff::redacted(error),"supervisor_unstarted":true}),
    )
}
