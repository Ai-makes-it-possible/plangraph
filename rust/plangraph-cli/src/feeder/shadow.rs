//! Compact, bounded history for the scheduled feeder shadow.
use super::notices::NoticeKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

pub(crate) const WINDOW_SECONDS: i64 = 30 * 60;

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Shadow {
    pub at: i64,
    pub host: String,
    pub batches: Vec<Vec<String>>,
    pub idle_slots: u64,
    pub reason: String,
    pub refusals: Value,
    #[serde(default)]
    pub outcome: Outcome,
    #[serde(default)]
    pub reason_code: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub placement: Value,
    #[serde(default)]
    pub notices: Vec<String>,
    #[serde(default)]
    pub notice_counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub leg: Option<String>,
    #[serde(default)]
    pub first_refused: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub writer_selection: Value,
    /// The limits and the live setting the tick ran with, which the settings export reads.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub limits: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub live: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_run: Option<bool>,
    /// The tick ended in an error instead of a decision.
    #[serde(default)]
    pub error: bool,
    /// Why the trial could not read or update the pick store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick_state_error: Option<String>,
}

/// Old samples can be displayed but cannot attest to successful evaluation.
#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    #[default]
    Legacy,
    Proposed,
    Refused,
    Excluded,
    Unavailable,
}

/// Give scheduled failures stable codes independent of adapter error details.
fn classification(decision: &Value, reason: &str) -> (Outcome, String) {
    let failed = decision["error"] == true;
    let (class, code) = if failed {
        (
            Outcome::Unavailable,
            match reason {
                "invalid policy" => "policy_invalid",
                "policy unreadable" => "policy_unreadable",
                "invalid tick_budget_seconds" => "policy_invalid",
                "tick_deadline" => "tick_deadline",
                _ => "source_unavailable",
            },
        )
    } else if decision["notice_kinds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|kind| NoticeKind::deserialize(kind).ok())
        .any(NoticeKind::source_gap)
        || decision["refusals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|reason| {
                matches!(reason, "attempts_unavailable" | "stale_facts")
                    || reason.starts_with("keeper_principal_unavailable:")
                    || reason.starts_with("feeder_backoff_unavailable:")
                    || reason.starts_with("landing_backlog_unavailable:")
            })
    {
        (Outcome::Unavailable, "source_unavailable")
    } else {
        match decision["decision"].as_str() {
            Some("would_spawn" | "spawned" | "pending") => (Outcome::Proposed, "eligible"),
            Some("excluded") => (Outcome::Excluded, "host_excluded"),
            Some("idle") => (Outcome::Refused, "idle"),
            _ => (Outcome::Refused, "admission_refused"),
        }
    };
    (class, code.into())
}

/// Decode a feeder decision or spawn card's keys in a stable order.
pub(crate) fn item_keys(row: &Value) -> Vec<String> {
    let mut keys: Vec<_> = row["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain(row["item_key"].as_str())
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// Record a tick that ended before it could read its settings, so oversight sees it.
pub fn record_refused_tick(home: &Path, reason: &str) -> io::Result<()> {
    let state = home.join(".local/state/plangraph/feeder");
    fs::create_dir_all(&state)?;
    let row = serde_json::json!({"decision":"refused", "reason":reason, "error":true});
    let at = chrono::Utc::now().timestamp();
    record(&state.join("shadow.json"), at, &row)
}

/// Retain a bounded window of decisions without copying prompts or cards to oversight.
pub(crate) fn record(path: &Path, at: i64, decision: &Value) -> io::Result<()> {
    let _lock = crate::atomic::try_lock(path)?;
    let mut samples: Vec<Shadow> = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    samples.retain(|row| (at.saturating_sub(WINDOW_SECONDS)..=at).contains(&row.at));
    // A dry tick proposes `would_start`; a live tick reports what it `started`.
    let batches: Vec<_> = decision["would_start"]
        .as_array()
        .or_else(|| decision["started"].as_array())
        .into_iter()
        .flatten()
        .map(item_keys)
        .filter(|keys| !keys.is_empty())
        .collect();
    let reason = decision["stopped"]
        .as_str()
        .or_else(|| decision["reason"].as_str())
        .unwrap_or("unknown");
    let (outcome, reason_code) = classification(decision, reason);
    let pick_state_error = decision["pick_state_error"]
        .as_str()
        .map(pg_worker_core::redact::redact);
    let (outcome, reason_code, reason) = match &pick_state_error {
        Some(fault) if outcome != Outcome::Unavailable => (
            Outcome::Unavailable,
            "pick_state_error".into(),
            fault.clone(),
        ),
        _ => (outcome, reason_code, pg_worker_core::redact::redact(reason)),
    };
    let safe_lines = |name: &str| {
        decision[name]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(pg_worker_core::redact::redact)
            .collect::<Vec<_>>()
    };
    let mut first_refused = decision["first_refused"].clone();
    if let Some(reason) = first_refused["reason"].as_str() {
        first_refused["reason"] = pg_worker_core::redact::redact(reason).into();
    }
    samples.push(Shadow {
        at,
        host: decision["host"].as_str().unwrap_or("unknown").into(),
        idle_slots: decision["capacity"]["new_writers_allowed"]
            .as_u64()
            .unwrap_or(0)
            .saturating_sub(batches.len() as u64),
        batches,
        reason,
        outcome,
        reason_code,
        placement: decision["placement"].clone(),
        refusals: serde_json::to_value(safe_lines("refusals"))?,
        notices: safe_lines("notices"),
        notice_counts: serde_json::from_value(decision["notice_counts"].clone())
            .unwrap_or_default(),
        leg: decision["leg"].as_str().map(str::to_owned),
        first_refused,
        writer_selection: decision["writer_selection"].clone(),
        limits: decision["limits"].clone(),
        live: decision["live"].clone(),
        dry_run: decision["dry_run"].as_bool(),
        error: decision["error"] == true,
        pick_state_error,
    });
    const SAMPLE_CAP: usize = 128;
    samples.drain(..samples.len().saturating_sub(SAMPLE_CAP));
    crate::atomic::write(path, &serde_json::to_vec(&samples)?)
}

#[cfg(test)]
#[test]
fn stale_quota_and_unreadable_landing_backlog_are_unavailable() {
    let backlog = "landing_backlog_unavailable: read failed";
    for row in [
        serde_json::json!({"decision":"refused", "notice_kinds":["quota_stale"]}),
        serde_json::json!({"decision":"refused", "refusals":[backlog]}),
    ] {
        assert_eq!(
            classification(&row, backlog),
            (Outcome::Unavailable, "source_unavailable".into())
        );
    }
}

/// A pick-store fault leaves the ordinary proposal in the sample and reports failed coverage.
#[cfg(test)]
#[test]
fn pick_store_fault_is_unavailable_beside_the_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shadow.json");
    let mut decision = serde_json::json!({
        "decision":"would_spawn",
        "reason":"eligible",
        "would_start":[{"item_key":"demo:A"}],
    });
    record(&path, 1000, &decision).unwrap();
    decision["pick_state_error"] = "pick_store_invalid".into();
    record(&path, 1001, &decision).unwrap();
    let samples: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let ordinary = &samples[0];
    assert_eq!(ordinary["outcome"], "proposed");
    assert!(ordinary.get("pick_state_error").is_none());
    let sample = &samples[1];
    assert_eq!(sample["batches"], serde_json::json!([["demo:A"]]));
    assert_eq!(sample["outcome"], "unavailable");
    assert_eq!(sample["reason_code"], "pick_state_error");
    assert_eq!(sample["reason"], "pick_store_invalid");
    assert_eq!(sample["pick_state_error"], "pick_store_invalid");
    assert_eq!(sample["error"], false);
}
