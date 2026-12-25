//! What a worker's spawner daemon says about itself, read from `pg-spawnd ready` over SSH.

use super::remote;
use pg_worker_core::{
    host_command,
    hosts::HostEntry,
    readiness_receipt::{parse, Receipt},
    worker_host::Readiness,
};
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

/// The daemon state a complete receipt names.
fn receipt(bytes: &[u8]) -> Option<Readiness> {
    Some(match parse(bytes)? {
        Receipt::Ready { .. } => Readiness::Ready,
        // Stale only: another failed check must not be hidden behind the replaced file.
        Receipt::Unready {
            stale: true,
            failed,
            ..
        } if failed == ["binary"] => Readiness::Stale,
        Receipt::Unready { failed, .. } => Readiness::Unavailable(failed),
        Receipt::Absent => Readiness::Unavailable(vec!["daemon".into()]),
    })
}
