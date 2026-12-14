//! Daily compatibility alerts for the routing watchdog.
use super::{write_outbox, SITE_COMMAND_FAILED};
use crate::run::record_io::{atomic_write_private, ensure_private_dir};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

/// Queue one Omnigraph contract alert per UTC day on this host.
pub fn enqueue_omnigraph_contract_mismatch(root: &Path, host: &str, now: u64) -> io::Result<()> {
    let day = now / 86_400;
    let markers = root.join("watchdog/omnigraph-contract");
    ensure_private_dir(&markers)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(markers.join("lock"))?;
    lock.lock()?;
    let id = format!("{:x}", Sha256::digest(format!("omnigraph-contract:{day}")));
    let marker = markers.join(&id);
    if marker.is_file() {
        return Ok(());
    }
    let event = json!({
        "kind": "alert",
        "rule": SITE_COMMAND_FAILED,
        "recipient": "routing",
        "item_key": "plangraph:LE-OMNIGRAPH-CONTRACT-ALERT",
        "command": "og-memory session-start api_contract_mismatch (owner omnigraph-maintainers)",
        "host": host,
        "exit": 1,
        "down_since": now,
        "observed_at": now,
        "event_id": id,
    });
    // Keeper deduplicates the shared daily message id across hosts and across
    // a replay after delivery but before this process saves its marker.
    write_outbox(
        root,
        &format!("{:020}-{SITE_COMMAND_FAILED}-{id}.json", day * 86_400),
        &event,
    )?;
    atomic_write_private(&marker, b"queued\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_alert_deduplicates_delivered_events_until_next_utc_day() {
        let root = tempfile::tempdir().unwrap();
        let outbox = root.path().join("watchdog/outbox");
        enqueue_omnigraph_contract_mismatch(root.path(), "fixture", 86_400).unwrap();
        let event = fs::read_dir(&outbox).unwrap().next().unwrap().unwrap();
        let other = tempfile::tempdir().unwrap();
        enqueue_omnigraph_contract_mismatch(other.path(), "another-fixture", 86_401).unwrap();
        let other_event = fs::read_dir(other.path().join("watchdog/outbox"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(event.file_name(), other_event.file_name());
        fs::remove_file(event.path()).unwrap();
        enqueue_omnigraph_contract_mismatch(root.path(), "fixture", 172_799).unwrap();
        assert_eq!(fs::read_dir(&outbox).unwrap().count(), 0);
        enqueue_omnigraph_contract_mismatch(root.path(), "fixture", 172_800).unwrap();
        assert_eq!(fs::read_dir(outbox).unwrap().count(), 1);
    }
}
