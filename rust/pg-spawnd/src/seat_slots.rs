//! Host-local review slot occupancy and reservation files.
use super::{
    catalog::{provider, Bucket},
    refused, Reservation, LOCK_NAME, RESERVATION_TTL, TOKEN_FIELD,
};
use crate::errors::ToolError;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};
/// The leg awarded to an active review, including a retry that moved it to another provider.
fn leg_of(record: &Value) -> Option<&Value> {
    let identified = |leg: &&Value| leg["id"].is_string();
    record
        .get("chosen_leg")
        .filter(identified)
        .or_else(|| {
            let leg = &record["attempts"]
                .as_array()?
                .iter()
                .rev()
                .find(|attempt| attempt["status"] == "running")?["leg"];
            Some(leg).filter(identified)
        })
        .or_else(|| record["plan"].get("first_leg").filter(identified))
}

/// The recorded leg of each live local review, excluding previews and launch failures.
fn live_legs(records: &[Value]) -> impl Iterator<Item = &Value> {
    records
        .iter()
        .filter(|r| {
            r["role"] == "review"
                && !crate::runs::terminal(r)
                && r["dry_run"] != true
                && r["origin_receipt"] != true
                && r["overflow_remote"] != true
        })
        .filter_map(leg_of)
}

/// Report currently recorded review seats by serving provider.
pub(super) fn provider_usage(records: &[Value]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for provider in live_legs(records).filter_map(provider) {
        *counts.entry(provider.to_owned()).or_default() += 1;
    }
    counts
}

/// Seats in a bucket: live review runs, plus reservations no run record names yet. A reservation whose
/// token a run record carries is that seat's: the run counts itself and the reservation is finished.
pub(super) fn occupied(
    state: &Path,
    records: &[Value],
    bucket: &Bucket,
    now: f64,
) -> (usize, Vec<PathBuf>) {
    let live = live_legs(records)
        .filter(|leg| bucket.contains(leg))
        .count();
    let named: std::collections::BTreeSet<&str> = records
        .iter()
        .filter_map(|r| r[TOKEN_FIELD].as_str())
        .collect();
    let dir = slot_dir(state, &bucket.key);
    let mut count = live;
    let mut finished = Vec::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(token) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if token == LOCK_NAME {
            continue;
        }
        let Some(at) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| t.trim().parse::<f64>().ok())
        else {
            continue;
        };
        if named.contains(token) || now - at >= RESERVATION_TTL {
            finished.push(path);
        } else {
            count += 1;
        }
    }
    (count, finished)
}

/// Locate the shared lock and reservations for an admission bucket.
fn slot_dir(state: &Path, leg: &str) -> PathBuf {
    let safe: String = leg
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    state.join("seat-slots").join(safe)
}

/// Serialize admission against a bucket, including aliases and concurrent review starts.
fn lock_leg(state: &Path, leg: &str) -> Result<pg_worker_core::lockfile::LockGuard, ToolError> {
    let dir = slot_dir(state, leg);
    std::fs::create_dir_all(&dir).map_err(|e| ToolError::Internal(e.to_string()))?;
    let path = dir.join(LOCK_NAME);
    for _ in 0..500 {
        match pg_worker_core::lockfile::try_lock(&path) {
            Ok(Some(guard)) => return Ok(guard),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(ToolError::Internal(e.to_string())),
        }
    }
    Err(refused(
        "seat_admission_busy: leg admission lock is held".into(),
    ))
}

/// Try a single bucket and read the deadline after locking and scanning its occupants.
pub(super) fn take(
    state: &Path,
    bucket: &Bucket,
    ports: &impl super::Ports,
    deadline: Option<f64>,
) -> Result<(usize, Option<Reservation>), ToolError> {
    let _lock = lock_leg(state, &bucket.key)?;
    let (count, stale) = occupied(
        state,
        &crate::records::list_runs(state),
        bucket,
        ports.now(),
    );
    for path in stale {
        let _ = std::fs::remove_file(path);
    }
    if count >= bucket.limit || deadline.is_some_and(|end| ports.monotonic() >= end) {
        return Ok((count, None));
    }
    let path = slot_dir(state, &bucket.key).join(format!("{}-{}", std::process::id(), nonce()));
    std::fs::write(&path, format!("{}\n", ports.now()))
        .map_err(|error| ToolError::Internal(error.to_string()))?;
    Ok((count, Some(Reservation(path))))
}

/// Unique within the process: two seats admitted in the same instant never share a slot file.
fn nonce() -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
