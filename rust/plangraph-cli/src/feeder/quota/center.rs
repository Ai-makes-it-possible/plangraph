//! Center envelope freshness and preservation of affirmative per-window evidence.
use super::{identity, observed, remaining, stamp, Value};
use std::path::Path;

fn has_codex_rows(rows: &Value) -> bool {
    rows.as_array().is_some_and(|rows| {
        rows.iter()
            .any(|row| identity(row).is_some_and(|(provider, _)| provider == "codex"))
    })
}

/// Whether the native feeder reads this host's quota instead of the center envelope.
pub(in crate::feeder) fn native_reads_local(local: Option<&Value>, supplied: Option<f64>) -> bool {
    supplied.is_some() || local.is_some_and(has_codex_rows)
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::feeder) struct StaleQuota(pub String, pub Option<Value>);

fn newest_codex_age(rows: &Value, now: i64) -> Option<i64> {
    rows.as_array()?
        .iter()
        .filter(|row| identity(row).is_some_and(|(provider, _)| provider == "codex"))
        .filter_map(|row| observed(row).and_then(stamp))
        .max()
        .map(|at| now.saturating_sub(at))
}

/// Read the center envelope under the worker's own envelope and observation age limits.
pub(super) fn center_rows(
    text: Option<&str>,
    now: i64,
    max_age: i64,
    observation_max_age: i64,
) -> Result<Value, StaleQuota> {
    let doc: Option<Value> = text.and_then(|text| serde_json::from_str(text).ok());
    let observed_at = doc.as_ref().and_then(|doc| doc["observed_at"].as_i64());
    let rows = doc.as_ref().map_or(&Value::Null, |doc| &doc["rows"]);
    let snapshot_age = observed_at.map(|at| now.saturating_sub(at));
    let mut partial = None;
    let problem = if doc.is_none() {
        "no readable center quota snapshot"
    } else if snapshot_age.is_none() {
        "center quota snapshot has no valid observed_at"
    } else if snapshot_age.is_some_and(|age| !(0..=max_age).contains(&age)) {
        "center quota snapshot is outside its freshness window"
    } else if remaining(rows, now, observation_max_age).is_none() {
        partial = Some(rows.clone());
        "center quota snapshot has no usable codex observation"
    } else {
        return Ok(rows.clone());
    };
    let age_text = |age: Option<i64>| age.map_or_else(|| "unknown".into(), |age| format!("{age}s"));
    Err(StaleQuota(format!(
        "quota_stale: {problem}; snapshot age {} (limit {max_age}s); codex observation age {} (limit {observation_max_age}s)",
        age_text(snapshot_age),
        age_text(newest_codex_age(rows, now)),
    ), partial))
}

/// A host with its own codex observations keeps its local reader. Otherwise live
/// admission reads the center snapshot. A quota supplied in explicit facts keeps
/// the existing fallback for an unavailable local reader.
pub(in crate::feeder) fn rows_for_host(
    local: Option<Value>,
    supplied: Option<f64>,
    center: &Path,
    now: i64,
    max_age: i64,
    observation_max_age: i64,
) -> Result<Option<Value>, StaleQuota> {
    if native_reads_local(local.as_ref(), supplied) {
        return Ok(local);
    }
    center_rows(
        std::fs::read_to_string(center).ok().as_deref(),
        now,
        max_age,
        observation_max_age,
    )
    .map(Some)
}
