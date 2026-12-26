//! What a stop leaves on disk besides the launch record: the lane copy and the sidecar of a
//! stop that is not finished (SESSION-AUTO-CLOSE, docs/SESSION-LIFECYCLE.md).

use crate::host::Host;
use crate::record::{write_durable, Record};
use serde_json::{json, Value};
use std::path::PathBuf;
mod lane;
pub(crate) use lane::launch_order;
pub use lane::{repair_lane_copies, write_lane_resume};

/// What a stop will publish, taken before anything is signalled.
pub fn snapshot(
    host: &dyn Host,
    rec: &Record,
    handle: &str,
    reason: &str,
    status_head: Option<&str>,
) -> Value {
    let cwd = rec.str("cwd").map(PathBuf::from);
    // A failed lookup stays unknown, never a substitute.
    json!({"agent": rec.agent().name(), "handle": handle, "reason": reason,
        "head": cwd.as_deref().and_then(|c| host.git_head(c)),
        "worktree": cwd.as_deref().and_then(|c| host.worktree_id(c)),
        "status_head": status_head, "round": rec.resume_round(), "stopped_ts": host.now(),
        "sequence": rec.sequence().saturating_add(1),
        "launch_ts": rec.u64("ts"), "launch_run": rec.str("run_id")})
}

/// Append one stop event per transition, including stops in the same second after a resume.
pub(super) fn write_stop_log(host: &mut dyn Host, rec: &Record, snap: &Value) -> bool {
    let handle = snap["handle"].as_str().unwrap_or_default();
    let at = snap["stopped_ts"].as_u64().unwrap_or(0).to_string();
    let launch = snap["launch_ts"].as_u64().unwrap_or(0).to_string();
    let sequence = snap["sequence"].as_u64().map(|n| n.to_string());
    let mut id = vec![
        ("handle", handle),
        ("stopped_ts", at.as_str()),
        ("launch_ts", launch.as_str()),
    ];
    let suffix = sequence.as_deref().map_or_else(String::new, |sequence| {
        id.push(("sequence", sequence));
        format!(" sequence={sequence}")
    });
    if host.log_has("stop", &id) {
        return true;
    }
    let now = host.now();
    let age = now.saturating_sub(rec.u64("ts").unwrap_or(now));
    host.log(&format!(
        "event=stop name={} age_s={age} reason={} ram_freed_mb={} handle={handle} stopped_ts={at} launch_ts={launch}{suffix}",
        rec.label(),
        snap["reason"].as_str().unwrap_or_default(),
        snap["ram_freed_mb"].as_str().unwrap_or("unknown"),
    ))
}

/// How far a stop got, written into its sidecar. Only `STOPPED` is evidence that the session
/// was stopped by this stop: an `ATTEMPT` may have failed, been aborted or crashed.
pub const ATTEMPT: &str = "attempt";
/// The stop command succeeded; the record and the log line may still be missing.
pub const STOPPED: &str = "stopped";
/// The stop line is in the log; only the removal of the sidecar is left.
pub const LOGGED: &str = "logged";

/// The sidecar of a stop that is not finished: `<record>.pending`, the snapshot taken before the
/// session was touched, with its phase. It exists from before the signal until the stop line is
/// in the log, so a failed record write or log append is finished by a later tick from the same
/// snapshot, and never from a second look at a worktree that moved on. Not a `.json`: it is no
/// launch record.
pub fn pending_path(rec: &Record) -> PathBuf {
    rec.path.with_extension("pending")
}

/// The phase a sidecar names: a closed set. The writer always supplies one of the three, so a
/// missing key, a wrong type and any other string are all `Unknown`: it proves nothing, is kept
/// untouched and is never acted on as a stop.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Attempt,
    Stopped,
    Logged,
    Unknown,
}

pub fn phase(snap: &Value) -> Phase {
    match snap.get("phase").and_then(Value::as_str) {
        Some(ATTEMPT) => Phase::Attempt,
        Some(STOPPED) => Phase::Stopped,
        Some(LOGGED) => Phase::Logged,
        _ => Phase::Unknown,
    }
}

/// A snapshot from before a resume acknowledgement cannot drive a newer stop.
fn same_launch(snap: &Value, rec: &Record) -> bool {
    let sequence = snap["sequence"].as_u64();
    let current = rec.sequence();
    let in_phase = match sequence {
        None => current == 0,
        Some(seq) => {
            seq == current.saturating_add(1)
                || (seq == current && rec.stopped() && rec.resume_u64("sequence") == Some(seq))
        }
    };
    snap.get("handle").and_then(Value::as_str) == rec.handle()
        && snap.get("launch_ts").and_then(Value::as_u64) == rec.u64("ts")
        && snap.get("launch_run").and_then(Value::as_str) == rec.str("run_id")
        && in_phase
}

/// The sidecar's snapshot when it belongs to this launch.
pub fn read_pending(rec: &Record) -> Option<Value> {
    let snap: Value = serde_json::from_slice(&std::fs::read(pending_path(rec)).ok()?).ok()?;
    same_launch(&snap, rec).then_some(snap)
}

/// Write the sidecar with `phase` (owner-only, atomic); the snapshot's own phase moves with it.
pub fn write_pending(rec: &Record, snap: &mut Value, phase: &str) -> std::io::Result<()> {
    snap["phase"] = json!(phase);
    write_durable(&pending_path(rec), snap.to_string().as_bytes())
}

/// Remove the sidecar; one that stays behind is reported (the run exits non-zero).
pub fn drop_pending(host: &mut dyn Host, rec: &Record, failures: &mut u32) {
    match std::fs::remove_file(pending_path(rec)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            *failures += 1;
            host.log(&format!(
                "event=stop-pending-left name={} error={e}",
                rec.label()
            ));
        }
    }
}
