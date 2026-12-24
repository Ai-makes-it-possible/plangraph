//! The last sign of life of each agent, and which of them have been silent too long.
use super::agent_view_projection::epoch;
use pg_spawnd::context_usage::newest_transcript;
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, time::UNIX_EPOCH};

/// The route legs that `run_watchdog_limits.py` gives longer than their role, in minutes.
pub(super) const LEG_STALL_MIN: [(&str, f64); 3] = [
    ("opencode-go-subq-savant", 60.0),
    ("opencode-go-muse-ember", 60.0),
    ("opencode-meta-muse-ember", 60.0),
];

/// The watchdog's stall limit of a role, as `run_watchdog_limits.py` sets it, in seconds.
pub(super) fn limit_s(role: Option<&str>) -> f64 {
    let writer = matches!(role, Some("implement" | "fix"));
    60.0 * if writer { 25.0 } else { 20.0 }
}

/// The id of a route leg, which a record holds alone or with what else it knows of the leg.
fn leg_id(leg: &Value) -> Option<&str> {
    let id = leg["id"].as_str().or_else(|| leg.as_str())?;
    (!id.is_empty()).then_some(id)
}

/// The leg that a run is on: the recorded one, else the first of its plan not tried yet.
fn leg_of(record: &Value) -> Option<&str> {
    let recorded = ["chosen_leg", "leg", "launching_leg"]
        .iter()
        .find_map(|key| leg_id(&record[*key]));
    recorded.or_else(|| {
        let tried: Vec<_> = record["attempts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|attempt| leg_id(&attempt["leg"]))
            .collect();
        record["plan"]["legs"]
            .as_array()?
            .iter()
            .filter_map(leg_id)
            .find(|leg| !tried.contains(leg))
    })
}

/// The stall limit that the watchdog holds the run of `record` to, in seconds: the minutes its
/// card sets, else those of its role, widened by its leg and by the measured `table` of the
/// class of its card.
pub(super) fn limit_of(record: &Value, table: Option<&Value>) -> f64 {
    let (role, card) = (record["role"].as_str(), &record["card"]);
    if let Some(minutes) = card["stall_min"].as_f64().filter(|minutes| *minutes > 0.0) {
        return 60.0 * minutes;
    }
    let leg = leg_of(record);
    let of_leg = LEG_STALL_MIN
        .iter()
        .find(|(id, _)| Some(*id) == leg)
        .map(|(_, minutes)| *minutes);
    let of_class = card["card_class"]
        .as_str()
        .zip(role)
        .and_then(|(class, role)| table?[class][role]["stall_min"].as_f64());
    [of_leg, of_class]
        .into_iter()
        .flatten()
        .fold(limit_s(role), |limit, minutes| limit.max(60.0 * minutes))
}

/// When the writer of a running record was launched. The start of a run is that of its first
/// attempt, so it says nothing of a later one.
fn launched(record: &Value) -> Option<f64> {
    epoch(&record["launch_started"]).or_else(|| {
        let first = record["attempts"]
            .as_array()
            .is_none_or(|all| all.len() <= 1);
        first.then(|| epoch(&record["started"])).flatten()
    })
}

/// Seconds since the sign of life that a record or a job state holds. A running writer that has
/// printed nothing yet is silent since its launch.
pub(super) fn record_age(record: &Value, now: f64) -> Option<f64> {
    let unheard =
        record["status"] == "running" && record.get("last_activity_ts") == Some(&Value::Null);
    let sign = if unheard {
        launched(record)
    } else {
        epoch(&record["last_activity_ts"]).or_else(|| epoch(&record["updatedAt"]))
    };
    sign.map(|sign| (now - sign).max(0.0))
}

/// The newest of what Claude writes of a session: its registry entry and its transcript.
pub(super) fn session_sign(home: &Path, registry: &Value) -> Option<f64> {
    let stated = registry["updatedAt"].as_f64().map(|ms| ms / 1000.0);
    let written = registry["sessionId"]
        .as_str()
        .and_then(|id| newest_transcript(&home.join(".claude"), id))
        .and_then(|(changed, _)| changed.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs_f64());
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

/// Mark each row whose last sign is older than its limit: the one of its record in `limits`,
/// by the place of the row, else the one of its role.
pub(super) fn mark(rows: &mut [Value], limits: &HashMap<usize, f64>) {
    for (at, row) in rows.iter_mut().enumerate() {
        let limit = limits.get(&at).copied();
        let limit = limit.unwrap_or_else(|| limit_s(row["role"].as_str()));
        row["quiet"] = json!(row["sign_s"].as_f64().is_some_and(|age| age > limit));
    }
}
