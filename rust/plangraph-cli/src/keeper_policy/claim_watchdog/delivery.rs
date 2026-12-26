//! Send watchdog alerts and record a receipt separately for each recipient.
use super::Idle;
use crate::feeder::Env;
use pg_worker_core::{
    bus_receipt::receipt_id, host_command::capture_with_environment_until,
    run::record_io::atomic_write_private,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const SEND_TIMEOUT: Duration = Duration::from_secs(8);

/// Send idle alerts under the usual lock wait, leaving the receipt file alone for empty pages.
pub(super) fn idle<'a>(
    config: &Path,
    env: &Env,
    rows: impl Iterator<Item = &'a Idle>,
) -> Result<(), String> {
    let mut rows = rows.peekable();
    if rows.peek().is_none() {
        return Ok(());
    }
    Locked::open(config, false)?.send(env, rows, None)
}

/// Keep the receipt file locked from the first read through the last write.
pub(super) struct Locked {
    state: PathBuf,
    _lock: File,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Delivery(String, i64, i64, String, #[serde(default)] bool);

impl Locked {
    /// Pending delivery defers immediately when another sender holds the receipt lock.
    pub(super) fn open(config: &Path, pending: bool) -> Result<Self, String> {
        let state = config.with_file_name("claim-watchdog.json");
        let lock = if pending {
            crate::atomic::lock_for(&state, Duration::ZERO)
        } else {
            crate::atomic::try_lock(&state)
        }
        .map_err(|_| "claim watchdog delivery is busy")?;
        Ok(Self { state, _lock: lock })
    }

    /// Send each alert within its recipient timeout and persist each successful dispatch.
    pub(super) fn send<'a>(
        &self,
        env: &Env,
        rows: impl Iterator<Item = &'a Idle>,
        deadline: Option<Instant>,
    ) -> Result<(), String> {
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or("HOME is unset")?;
        let bus = crate::fleet_client::path(&home, env)?;
        let mut delivered: BTreeSet<Delivery> = match fs::read(&self.state) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| "invalid claim watchdog delivery state")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
            Err(_) => return Err("claim watchdog delivery state is unreadable".into()),
        };
        let mut refused = Vec::new();
        for row in rows {
            let observed = row.last_work.ok_or("missing claim work timestamp")?;
            let last_work = chrono::DateTime::from_timestamp(observed, 0)
                .ok_or("invalid claim work timestamp")?;
            let epoch = row.epoch.ok_or("missing claim epoch")?;
            let holder = row.holder.as_deref().ok_or("missing claim holder")?;
            let released = row.action == "released";
            let (kind, text) = if released {
                (
                    "claim_watchdog_release",
                    format!(
                        "{} epoch {epoch} was released after {:.2}h idle despite renewal",
                        row.key,
                        row.idle_hours.ok_or("missing claim idle hours")?
                    ),
                )
            } else {
                (
                    "claim_watchdog",
                    format!(
                        "{} epoch {epoch} has renewed without work since {}",
                        row.key,
                        last_work.to_rfc3339()
                    ),
                )
            };
            for recipient in BTreeSet::from(["routing", holder]) {
                let entry = Delivery(
                    row.key.clone(),
                    epoch,
                    observed,
                    recipient.to_owned(),
                    released,
                );
                if delivered.contains(&entry) {
                    continue;
                }
                let identity = serde_json::to_vec(&(kind, (&row.key, epoch, observed, recipient)))
                    .map_err(|_| "invalid claim alert identity")?;
                let digest = format!("{:x}", Sha256::digest(identity));
                let now = Instant::now();
                if deadline.is_some_and(|end| now >= end) {
                    return Err("pending delivery budget exhausted before send".into());
                }
                let latest = now + SEND_TIMEOUT;
                let result = capture_with_environment_until(
                    Command::new(&bus).args([
                        "send",
                        "--msg-id",
                        &digest[..32],
                        "--",
                        recipient,
                        &text,
                    ]),
                    deadline.map_or(latest, |end| end.min(latest)),
                );
                let accepted = result.ok().is_some_and(|output| {
                    let text = String::from_utf8_lossy(&output.stdout);
                    output.status.success()
                        && (receipt_id(&text).is_some()
                            || text.split_whitespace().next() == Some("queued"))
                });
                if !accepted {
                    refused.push(format!("{} to {recipient}", row.key));
                    continue;
                }
                delivered.retain(|old| old.0 != row.key || old.3 != recipient || old.4 != released);
                delivered.insert(entry);
                let bytes = serde_json::to_vec(&delivered)
                    .map_err(|_| "cannot encode claim watchdog delivery")?;
                atomic_write_private(&self.state, &bytes)
                    .map_err(|_| "cannot save claim watchdog delivery")?;
            }
        }
        if refused.is_empty() {
            Ok(())
        } else {
            Err(format!("could not deliver {}", refused.join(", ")))
        }
    }
}
