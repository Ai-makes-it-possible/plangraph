//! What a worker's spawner daemon says about itself, read from `pg-spawnd ready` over SSH.

use super::remote;
use pg_worker_core::{host_command, hosts::HostEntry, worker_host::Readiness};
use serde_json::Value;
use std::time::Duration;

/// Ask a reachable host's daemon. A failed or timed out SSH call is a fault of the connection and
/// says nothing about the daemon.
pub(super) fn readiness(host: &HostEntry, budget: Duration) -> Option<Readiness> {
    let mut command = remote(host).ok()?;
    command.args(["pg-spawnd", "ready"]);
    let reply = host_command::capture(&mut command, budget).ok()?;
    receipt(&reply.stdout)
}

/// Read a well-formed readiness receipt; anything else is no answer.
fn receipt(bytes: &[u8]) -> Option<Readiness> {
    let reply: Value = serde_json::from_slice(bytes).ok()?;
    let checks = reply["checks"].as_object()?;
    match reply["status"].as_str()? {
        "ready" => Some(Readiness::Ready),
        "absent" => Some(Readiness::Unavailable(Vec::new())),
        "unready" if reply["checks"]["binary"] == "stale" => Some(Readiness::Stale),
        "unready" => {
            let failed: Vec<_> = checks
                .iter()
                .filter(|(_, status)| *status != "ok")
                .map(|(name, _)| name.clone())
                .collect();
            (!failed.is_empty()).then_some(Readiness::Unavailable(failed))
        }
        _ => None,
    }
}
