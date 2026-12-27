//! Observe stopped builds across pressure ticks, using the existing disk alert outbox.
use super::builds::{boot_id, owned_task};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    path::Path,
    time::{Duration, Instant},
};

const ALARM_AFTER: u64 = 10 * 60;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Stops {
    boot: String,
    since: BTreeMap<String, u64>,
    alerted: bool,
    pending: Vec<u64>,
}

impl Stops {
    /// Start each identity's clock on its first stopped sample and latch one host alarm.
    pub(super) fn observe(&mut self, at: u64, boot: String, ids: Vec<String>) -> bool {
        let was_alerted = self.alerted && self.boot == boot;
        if self.boot != boot {
            self.since.clear();
        }
        self.boot = boot;
        self.since = ids
            .into_iter()
            .map(|id| {
                let since = self.since.get(&id).copied().unwrap_or(at).min(at);
                (id, since)
            })
            .collect();
        let oldest = self
            .since
            .values()
            .min()
            .copied()
            .filter(|since| at - since > ALARM_AFTER);
        self.alerted = oldest.is_some();
        if let Some(since) = oldest.filter(|_| !was_alerted) {
            self.pending.push(since);
            self.alerted = true;
        }
        was_alerted && !self.alerted
    }

    /// Whether the outbox still owes a stopped-build alarm.
    pub(super) fn pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Deliver one host-level alarm to each established recipient, using a stable event ID.
    pub(super) fn publish(&self, state: &Path, host: &str, recipient: &str) -> io::Result<()> {
        for &since in &self.pending {
            crate::host_link::enqueue_disk_hygiene_to(
                state,
                Duration::from_secs(since),
                host,
                recipient,
                serde_json::json!({
                    "rule": super::STOPPED_BUILD_RULE,
                    "item_key": "plangraph:HYGIENE-COUNTS-HAND-WRITER-CLONES",
                    "device": 0,
                    "status": "alarm",
                    "message": "builds stopped for more than 10 minutes",
                }),
            )?;
        }
        Ok(())
    }

    /// The saved alarms have reached the outbox.
    pub(super) fn acknowledge(&mut self) {
        self.pending.clear();
    }
}

/// Sample only stopped Cargo and rustc executables owned by the worker account.
pub(super) fn sample() -> io::Result<(String, Vec<String>)> {
    let boot = boot_id()?;
    let end = Instant::now() + Duration::from_secs(4);
    // SAFETY: geteuid takes no arguments.
    let uid = unsafe { libc::geteuid() };
    let mut ids = Vec::new();
    for entry in fs::read_dir("/proc")? {
        if Instant::now() >= end {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "stopped build sample expired",
            ));
        }
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let path = entry.path();
        let Some(stat) = owned_task(&path, uid)? else {
            continue;
        };
        if !matches!(stat.state, b'T' | b't') {
            continue;
        }
        let exe = match fs::read_link(path.join("exe")) {
            Ok(exe) => exe,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if exe
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| matches!(name, "cargo" | "rustc"))
        {
            ids.push(format!("{pid}/{}", stat.started));
        }
    }
    Ok((boot, ids))
}
