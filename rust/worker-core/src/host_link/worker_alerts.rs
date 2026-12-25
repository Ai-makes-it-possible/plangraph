//! The queued worker alerts: their names, and the one lock under which an entry at such a name is
//! published or moved aside.
use super::write_outbox;
use crate::{
    lockfile::{lock_private, LockGuard},
    run::record_io::ensure_private_dir,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io, path::Path, time::Duration};

/// The longest wait for the outbox, which is held for one write or one move.
const OUTBOX_WAIT: Duration = Duration::from_secs(5);

/// Hold the worker alert outbox under `root`. While it is held no alert is published there, so
/// the entry a name shows stays the entry a move takes.
pub fn lock_worker_alerts(root: &Path) -> io::Result<LockGuard> {
    let dir = root.join("watchdog");
    ensure_private_dir(&dir)?;
    lock_private(&dir.join("outbox.lock"), OUTBOX_WAIT).map_err(io::Error::other)
}

/// Publish one worker alert, under a name that carries its place in the queue and its content.
pub(crate) fn enqueue_worker_alert(root: &Path, event: &Value) -> io::Result<()> {
    let host = event["host"]
        .as_str()
        .filter(|host| crate::fleet_series::valid_host(host))
        .ok_or_else(|| io::Error::other("invalid worker alert host"))?;
    let now = event["observed_at"]
        .as_u64()
        .ok_or_else(|| io::Error::other("invalid worker alert time"))?;
    let sequence = event["sequence"]
        .as_u64()
        .ok_or_else(|| io::Error::other("invalid worker alert sequence"))?;
    let id = format!("{:x}", Sha256::digest(serde_json::to_vec(event)?));
    let mut event = event.clone();
    event["event_id"] = json!(id);
    let _held = lock_worker_alerts(root)?;
    write_outbox(
        root,
        &format!("{now:020}-worker-host-{host}-{sequence:020}-{id}.json"),
        &event,
    )
}

/// Whether `name` is a worker alert's place in the outbox.
pub fn worker_alert_filename(name: &str) -> bool {
    name.as_bytes()
        .get(..20)
        .is_some_and(|head| head.iter().all(u8::is_ascii_digit))
        && name
            .get(20..)
            .is_some_and(|tail| tail.starts_with("-worker-host-") && tail.ends_with(".json"))
}

/// Publishing waits for whoever holds the outbox.
#[test]
fn an_alert_is_published_only_while_the_outbox_is_free() {
    let root = tempfile::tempdir().unwrap();
    let event = json!({"host":"guest","observed_at":1,"sequence":1});
    let outbox = root.path().join("watchdog/outbox");
    let queued = || std::fs::read_dir(&outbox).map_or(0, Iterator::count);
    let held = lock_worker_alerts(root.path()).unwrap();
    std::thread::scope(|scope| {
        let publish = scope.spawn(|| enqueue_worker_alert(root.path(), &event));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(queued(), 0);
        drop(held);
        publish.join().unwrap().unwrap();
    });
    assert_eq!(queued(), 1);
}
