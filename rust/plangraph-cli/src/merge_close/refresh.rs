//! Poll the Keeper merge index and render terminal responses.
use super::{
    preflight::{passing, Manager, Restart},
    Refresh,
};
use crate::feeder::{Transport, KEEPER_TIMEOUT};
use serde_json::{json, Value};
use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

/// Why a refresh control request got no status.
enum Lost {
    /// The Keeper was refreshing or restarting, so the job's tick is only skipped.
    Refreshing,
    Failed(String),
}

/// What the job already knows about a scan when it asks again.
#[derive(Clone, Copy, Default)]
struct Scanning {
    /// A reply said that a scan runs, which explains a later timeout outside a timer job.
    running: bool,
    /// It named its generation, which explains a later timeout or lost connection.
    named: bool,
}

/// Retry timed-out control requests within the wait. With `restart`, the opening wait of a timer
/// job, also retry the requests that a restarting Keeper loses.
fn refresh_call(
    control: &dyn Transport,
    action: &str,
    deadline: Instant,
    restart: Option<&Restart>,
    scanning: Scanning,
) -> Result<Value, Lost> {
    let mut refreshing = false;
    let mut backoff = Duration::from_millis(250);
    loop {
        match control.call("close_merged_auto", Some(json!({"refresh": action}))) {
            Err(error) if error == KEEPER_TIMEOUT || restart.is_some() && passing(&error) => {
                refreshing |= match restart {
                    // A timer job skips a tick on evidence only, also after a timeout.
                    Some(restart) => restart.seen() || scanning.named,
                    // Other runs retry timeouts only, which a running scan explains.
                    None => scanning.running,
                };
                let remaining = deadline.saturating_duration_since(Instant::now());
                if backoff >= remaining {
                    return Err(if refreshing {
                        Lost::Refreshing
                    } else {
                        Lost::Failed(error)
                    });
                }
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(2));
            }
            result => return result.map_err(Lost::Failed),
        }
    }
}

#[derive(PartialEq)]
enum Scan {
    Ready,
    Running,
    Idle,
}

/// Validate every control reply, including the initial start or resume.
fn scan_status(action: &str, reply: &Value) -> Result<Scan, String> {
    match reply["scan"].as_str() {
        Some("ready") => Ok(Scan::Ready),
        Some("running") => Ok(Scan::Running),
        Some("idle") => Ok(Scan::Idle),
        _ => Err(refresh_error(action, reply)),
    }
}

/// Write diagnostic fields as JSON values so multiline details stay on one journal line.
pub(super) fn refresh_error(action: &str, reply: &Value) -> String {
    let summary = if reply["scan"] == "failed" {
        "keeper merge index refresh failed"
    } else {
        "keeper reply has no valid merge index status"
    };
    let mut error = format!("{summary} refresh={action}");
    for field in [
        "scan",
        "error",
        "reason",
        "msg",
        "step",
        "item",
        "key",
        "seconds",
        "elapsed_seconds",
        "generation",
        "budget_seconds",
    ] {
        if let Some(value) = reply.get(field).filter(|value| !value.is_null()) {
            let detail = match value.as_str() {
                Some(text) if matches!(field, "error" | "reason" | "msg" | "step") => {
                    json!(pg_worker_core::redact::redact(text))
                }
                _ => value.clone(),
            };
            let _ = write!(error, " {field}={detail}");
        }
    }
    error
}

/// Wait for the keeper scan, resuming it if a replacement keeper has lost its refresh state.
/// `rides_out_restarts` marks the wait of a timer job before any close request; otherwise a lost
/// connection fails the job.
pub(super) fn refresh_index(
    control: &dyn Transport,
    timeout: Duration,
    resume: bool,
    rides_out_restarts: bool,
) -> Result<Refresh, String> {
    let begun = Instant::now();
    let deadline = begun + timeout;
    let restart = rides_out_restarts.then(|| Restart::watch(&Manager));
    let pending = || Refresh::Pending {
        waited_secs: begun.elapsed().as_secs(),
    };
    let verb = if resume { "resume" } else { "start" };
    let unknown = Scanning::default();
    let started = match refresh_call(control, verb, deadline, restart.as_ref(), unknown) {
        Err(Lost::Refreshing) => return Ok(pending()),
        Err(Lost::Failed(error)) => return Err(error),
        Ok(reply) => reply,
    };
    let named = |reply: &Value| reply["generation"].as_u64().is_some_and(|one| one > 0);
    let mut running = scan_status(verb, &started)? == Scan::Running;
    let mut scanning = Scanning {
        running,
        named: running && named(&started),
    };
    let mut action = "status";
    loop {
        let reply = match refresh_call(control, action, deadline, restart.as_ref(), scanning) {
            Err(Lost::Refreshing) => return Ok(pending()),
            Err(Lost::Failed(error)) => return Err(error),
            Ok(reply) => reply,
        };
        let scan = scan_status(action, &reply)?;
        if scan == Scan::Ready {
            return Ok(Refresh::Ready);
        }
        scanning.running = true;
        running |= scan == Scan::Running;
        scanning.named |= scan == Scan::Running && named(&reply);
        action = if scan == Scan::Idle {
            "resume"
        } else {
            "status"
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            // For a timer job a scan that never named its generation attests no refresh.
            let unproven = running && !scanning.named;
            return match restart.as_ref() {
                Some(restart) if unproven && !restart.seen() => Err(refresh_error(action, &reply)),
                _ => Ok(pending()),
            };
        }
        std::thread::sleep(remaining.min(Duration::from_secs(1)));
    }
}
