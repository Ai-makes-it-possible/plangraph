//! Alert when review seats keep ending without a verdict for one cause.
//!
//! `plangraph review` sees every seat outcome, whichever spawner (Python or Rust) ran it, so the
//! one watcher lives here. Seats are booked in `no_verdict.jsonl` and alerts in `alerts.jsonl`
//! of the review state directory; two seats with different run ids and the same normalised cause
//! inside the window are one incident, and the incidents of a cause do not depend on the order
//! in which the seats were booked.
use super::SeatOutcome;
use pg_worker_core::lockfile::{try_lock, LockGuard};
use pg_worker_core::review_split::SeatVerdict;
use regex::Regex;
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

const WINDOW_S: i64 = 1800;
const REPEAT: usize = 2;

/// The cause with run ids, paths and numbers removed, so the same cause groups across seats.
fn normalise(reason: &str) -> String {
    static IDS: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"run-[0-9a-f]+|\S*/\S*").unwrap());
    static DIGITS: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());
    let reason = pg_worker_core::redact::redact(reason);
    let line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let flat = DIGITS
        .replace_all(&IDS.replace_all(&line, "<x>"), "#")
        .into_owned();
    flat.chars().take(160).collect()
}

/// Read the valid rows of a booking or incident journal.
fn rows(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Takes the worker-core advisory lock on `<dir>/no_verdict.lock`; the OS releases it with the
/// process, so a killed holder never silences the alert and the lock file is never unlinked.
fn take_lock(dir: &Path) -> Option<LockGuard> {
    let path = dir.join("no_verdict.lock");
    let began = Instant::now();
    loop {
        if let Ok(Some(guard)) = try_lock(&path) {
            return Some(guard);
        }
        if began.elapsed() > Duration::from_secs(3) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether this outcome is a seat that ended without a verdict: it neither passed nor is
/// still pending, and the run either did not complete or its answer had no verdict. A completed
/// run with an explicit verdict has one whatever its exit code (a denied-tools OpenCode review
/// ends exit 1 with a final REQUEST_CHANGES).
fn is_no_verdict(seat: &SeatOutcome) -> bool {
    !seat.passed
        && seat.verdict != Some(SeatVerdict::Pending)
        && (seat.status != "completed" || seat.verdict.is_none())
}

/// The one booking path of a terminal seat, used by the foreground review and by the deferred
/// finisher of a seat that was pending: books a no-verdict outcome at its terminal time.
pub(super) fn book(state: &Path, seat: &SeatOutcome, record: &Value) {
    if !is_no_verdict(seat) || !pg_worker_core::run::record::valid_run_id(&seat.run_id) {
        return;
    }
    let ended_at = record["ended"]
        .as_f64()
        .filter(|value| value.is_finite())
        .unwrap_or_else(pg_worker_core::run::finalize::now) as i64;
    note(
        state,
        &seat.run_id,
        seat.reason.as_deref().unwrap_or("no_verdict_line"),
        ended_at,
    );
}

/// Book one terminal run and return every fresh incident this booking completed.
fn note(dir: &Path, run_id: &str, reason: &str, now: i64) -> Vec<Value> {
    recompute(dir, run_id, reason, now).unwrap_or_default()
}

/// Update the booking and alert files under their shared advisory lock.
fn recompute(dir: &Path, run_id: &str, reason: &str, now: i64) -> Option<Vec<Value>> {
    let cause = normalise(reason);
    fs::create_dir_all(dir).ok()?;
    let _lock = take_lock(dir)?;
    let (seats, alerts) = (dir.join("no_verdict.jsonl"), dir.join("alerts.jsonl"));
    // Booking a run is idempotent: a retry never moves its terminal time or counts it twice.
    if rows(&seats).iter().any(|row| row["run_id"] == run_id) {
        return None;
    }
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(&seats)
        .ok()?;
    writeln!(
        file,
        "{}",
        json!({"ts": now, "run_id": run_id, "reason": cause})
    )
    .ok()?;
    // The incidents of one cause are a pure function of the booked seats, never of their booking
    // order: seats are clustered chronologically, a cluster spans at most one window from its
    // first seat, and a cluster of REPEAT seats is one incident stamped with its latest terminal
    // time. `alerts.jsonl` holds the current incidents: the lines of this cause are replaced by
    // the recomputed set, so every booking order ends in the same file.
    let mut same: Vec<(i64, String)> = Vec::new();
    for row in rows(&seats) {
        let id = row["run_id"].as_str().unwrap_or_default().to_owned();
        if let (true, Some(ts)) = (row["reason"] == cause.as_str(), row["ts"].as_i64()) {
            if !same.iter().any(|(_, seen)| *seen == id) {
                same.push((ts, id));
            }
        }
    }
    same.sort();
    let mut incidents: Vec<Value> = Vec::new();
    let mut start = 0;
    while start < same.len() {
        let end = same[start..]
            .iter()
            .take_while(|(ts, _)| ts - same[start].0 <= WINDOW_S)
            .count()
            + start;
        let cluster = &same[start..end];
        start = end;
        if cluster.len() >= REPEAT {
            let ids: Vec<&String> = cluster.iter().map(|(_, id)| id).collect();
            incidents.push(json!({
                "ts": cluster[cluster.len() - 1].0, "first": cluster[0].0,
                "kind": "no_verdict_repeat", "reason": cause, "seats": ids,
            }));
        }
    }
    let before = rows(&alerts);
    let mut kept: Vec<Value> = before
        .iter()
        .filter(|row| row["reason"] != cause.as_str())
        .cloned()
        .collect();
    kept.extend(incidents.iter().cloned());
    let mut text = String::new();
    for row in &kept {
        text.push_str(&row.to_string());
        text.push('\n');
    }
    if kept.is_empty() && !alerts.exists() {
        return None;
    }
    crate::atomic::write(&alerts, text.as_bytes()).ok()?;
    // Announce an incident the first time it appears. It keeps its identity while seats join it:
    // a later seat moves its stamp (same first seat), an earlier seat moves its first seat (same
    // stamp), so neither makes it new.
    let fresh: Vec<_> = incidents
        .into_iter()
        .filter(|incident| {
            !before.iter().any(|row| {
                row["reason"] == cause.as_str()
                    && (row["first"] == incident["first"] || row["ts"] == incident["ts"])
            })
        })
        .collect();
    for incident in &fresh {
        eprintln!(
            "no_verdict_alert {} review seats ended without a verdict: {cause}; seats={}",
            incident["seats"].as_array().map_or(0, Vec::len),
            incident["seats"],
        );
    }
    Some(fresh)
}

#[cfg(test)]
#[path = "review_no_verdict_tests.rs"]
mod tests;
