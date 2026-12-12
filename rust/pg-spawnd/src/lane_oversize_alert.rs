//! One-time admission alerts for oversized run records.
use pg_worker_core::{
    lockfile::try_lock,
    run::record_io::{atomic_write_private, ensure_private_dir},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{io, path::Path, time::UNIX_EPOCH};

/// Queue an alert on the existing watchdog bridge and preserve its stamp after delivery.
pub(super) fn queue(state: &Path, run: &str, bytes: u64) -> io::Result<()> {
    let id = format!("{:x}", Sha256::digest(format!("oversize-record:{run}")));
    let name = format!("{id}.json");
    let watchdog = state.join("watchdog");
    let alerts = watchdog.join("alerts");
    let stamp = alerts.join(&name);
    if stamp.is_file() {
        return Ok(());
    }
    ensure_private_dir(&alerts)?;
    let Some(_lock) = try_lock(&alerts.join(format!("{id}.lock"))).map_err(io::Error::other)?
    else {
        return Ok(());
    };
    if stamp.is_file() {
        return Ok(());
    }
    let mut event = json!({
        "rule": "oversize-record",
        "kind": "alert",
        "recipient": "routing",
        "event_id": id,
        "run_id": run,
        "bytes": bytes,
        "limit": crate::record_file::MAX_RECORD_BYTES,
    });
    let outbox = watchdog.join("outbox").join(name);
    if !outbox.is_file() {
        atomic_write_private(&outbox, &serde_json::to_vec(&event)?)?;
    }
    event["sent"] = json!(UNIX_EPOCH.elapsed().unwrap_or_default().as_secs());
    event["count"] = json!(1);
    atomic_write_private(&stamp, &serde_json::to_vec(&event)?)
}
