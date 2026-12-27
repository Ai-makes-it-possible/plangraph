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
// Allow three missed 20 s timer ticks and the timer's 1 s accuracy window.
const MAX_SAMPLE_GAP: u64 = 4 * 20 + 1;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Stops {
    boot: String,
    #[serde(default)]
    last_at: Option<u64>,
    since: BTreeMap<String, u64>,
    alerted: bool,
    pending: Vec<u64>,
}

impl Stops {
    /// Start each identity's clock on its first stopped sample and latch one host alarm.
    pub(super) fn observe(&mut self, at: u64, boot: String, ids: Vec<String>) -> bool {
        let was_alerted = self.alerted && self.boot == boot;
        let continuous = self.boot == boot
            && self
                .last_at
                .and_then(|last| at.checked_sub(last))
                .is_some_and(|gap| gap <= MAX_SAMPLE_GAP);
        if !continuous {
            self.since.clear();
        }
        self.boot = boot;
        self.last_at = Some(at);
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
        self.alerted = oldest.is_some() || was_alerted && !self.since.is_empty();
        if let Some(since) = oldest.filter(|_| !was_alerted) {
            self.pending.push(since);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A gap restarts the observation window even if the same build is still stopped.
    #[test]
    fn stopped_build_gap_restarts_the_clock() {
        let mut stops = Stops::default();
        let sample = |stops: &mut Stops, at| {
            stops.observe(at, "boot".into(), vec!["process".into()]);
        };
        sample(&mut stops, 100);
        sample(&mut stops, 701);
        assert!(!stops.pending());
        for at in (723..=1329).step_by(22) {
            sample(&mut stops, at);
        }
        assert!(stops.pending());
        stops.acknowledge();
        sample(&mut stops, 1600);
        assert!(stops.alerted);
        assert!(!stops.pending());
        assert!(stops.observe(1640, "boot".into(), vec![]));
        assert!(!stops.alerted);
    }
}
