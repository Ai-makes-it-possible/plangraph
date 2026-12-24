//! The last sign of life of each agent, and which of them have been silent too long.
use super::agent_view_projection::epoch;
use serde_json::{json, Value};
use std::{fs, path::Path, time::UNIX_EPOCH};

/// The watchdog's stall limit of a role, as `run_watchdog_limits.py` sets it, in seconds.
pub(super) fn limit_s(role: Option<&str>) -> f64 {
    let writer = matches!(role, Some("implement" | "fix"));
    60.0 * if writer { 25.0 } else { 20.0 }
}

/// Seconds since the sign of life that a record or a job state holds.
pub(super) fn record_age(record: &Value, now: f64) -> Option<f64> {
    let sign = epoch(&record["last_activity_ts"]).or_else(|| epoch(&record["updatedAt"]))?;
    Some((now - sign).max(0.0))
}

/// The newest of what Claude writes of a session: its registry entry and its transcript.
/// Only the time of the transcript is read, never its text.
pub(super) fn session_sign(home: &Path, cwd: Option<&Path>, registry: &Value) -> Option<f64> {
    let stated = registry["updatedAt"].as_f64().map(|ms| ms / 1000.0);
    let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    let written = cwd
        .zip(registry["sessionId"].as_str())
        .and_then(|(cwd, id)| {
            if id.chars().any(|c| plain(c) != c) {
                return None;
            }
            let folder: String = cwd.to_string_lossy().chars().map(plain).collect();
            let file = home.join(".claude/projects").join(folder);
            let changed = fs::metadata(file.join(format!("{id}.jsonl"))).ok()?;
            let since = changed.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some(since.as_secs_f64())
        });
    match (stated, written) {
        (Some(one), Some(other)) => Some(one.max(other)),
        (one, other) => one.or(other),
    }
}

/// Give `row` the age `found` where that is newer than what it says.
pub(super) fn newer(row: &mut Value, found: Option<f64>) {
    let old = row["sign_s"].as_f64();
    if let Some(found) = found.filter(|found| old.is_none_or(|old| *found < old)) {
        row["sign_s"] = json!(found);
    }
}

/// Mark each row whose last sign is older than the limit of its role.
pub(super) fn mark(rows: &mut [Value]) {
    for row in rows {
        let limit = limit_s(row["role"].as_str());
        row["quiet"] = json!(row["sign_s"].as_f64().is_some_and(|age| age > limit));
    }
}
