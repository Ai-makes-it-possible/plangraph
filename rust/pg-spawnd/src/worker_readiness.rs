//! What a worker's spawner daemon says about itself, read from `pg-spawnd ready` over SSH.

use super::remote;
use pg_worker_core::{host_command, hosts::HostEntry, worker_host::Readiness};
use serde_json::Value;
use std::time::Duration;

/// The exchange's own time: an SSH connect (5 s) and `ready`'s 10 s deadline, which outlasts the
/// 8 s the daemon gives a hung adapter. An earlier slow probe takes none of it.
const BUDGET: Duration = Duration::from_secs(16);

/// Ask a reachable host's daemon. A failed or timed out SSH call is a fault of the connection and
/// says nothing about the daemon.
pub(super) fn readiness(host: &HostEntry) -> Option<Readiness> {
    let mut command = remote(host).ok()?;
    command.args(["pg-spawnd", "ready", "--receipt"]);
    let reply = host_command::capture(&mut command, BUDGET).ok()?;
    // Any other status is a fault of the connection, whatever arrived before it.
    if !reply.status.success() {
        return None;
    }
    receipt(&reply.stdout)
}

/// Read a well-formed readiness receipt; anything else is no answer.
fn receipt(bytes: &[u8]) -> Option<Readiness> {
    let reply: Value = serde_json::from_slice(bytes).ok()?;
    let checks = reply["checks"]
        .as_object()
        .filter(|checks| !checks.is_empty())?;
    let failed: Vec<_> = checks
        .iter()
        .filter(|(_, status)| *status != "ok")
        .map(|(name, _)| name.clone())
        .collect();
    // Only a daemon that answered has a running version.
    let answered = reply["version"].as_str().is_some_and(|v| !v.is_empty());
    match reply["status"].as_str()? {
        "ready" if answered && failed.is_empty() => Some(Readiness::Ready),
        "unready" if answered && reply["checks"]["binary"] == "stale" => Some(Readiness::Stale),
        "unready" if answered && !failed.is_empty() => Some(Readiness::Unavailable(failed)),
        "absent" if !failed.is_empty() => Some(Readiness::Unavailable(failed)),
        _ => None,
    }
}
