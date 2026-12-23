//! Compact, bounded history for the scheduled feeder shadow.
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
    pub notices: Vec<String>,
    #[serde(default)]
    pub notice_counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub leg: Option<String>,
    #[serde(default)]
    pub first_refused: Value,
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

/// Retain a bounded window of decisions without copying prompts or cards to oversight.
pub(super) fn record(path: &Path, at: i64, decision: &Value) -> io::Result<()> {
    let _lock = crate::atomic::try_lock(path)?;
    let mut samples: Vec<Shadow> = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    samples.retain(|row| (at.saturating_sub(WINDOW_SECONDS)..=at).contains(&row.at));
    let batches: Vec<_> = decision["would_start"]
        .as_array()
        .into_iter()
        .flatten()
        .map(item_keys)
        .filter(|keys| !keys.is_empty())
        .collect();
    let reason = decision["stopped"]
        .as_str()
        .or_else(|| decision["reason"].as_str())
        .unwrap_or("unknown");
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
        reason: pg_worker_core::redact::redact(reason),
        refusals: serde_json::to_value(safe_lines("refusals"))?,
        notices: safe_lines("notices"),
        notice_counts: serde_json::from_value(decision["notice_counts"].clone())
            .unwrap_or_default(),
        leg: decision["leg"].as_str().map(str::to_owned),
        first_refused,
    });
    const SAMPLE_CAP: usize = 128;
    samples.drain(..samples.len().saturating_sub(SAMPLE_CAP));
    crate::atomic::write(path, &serde_json::to_vec(&samples)?)
}
