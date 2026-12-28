//! Reserve, dispatch and settle the Keeper start budget for the exact granted epochs.
use crate::admission::writer_capacity_reason;
use crate::run::ended_runs::Wanted;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

mod dispatch;
mod reconcile;
pub use dispatch::dispatch;
pub use reconcile::reconcile;
#[cfg(test)]
mod tests;

/// Keeper requests used by both the feeder and the local owner.
pub trait Transport {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String>;
    fn call_before(
        &self,
        verb: &str,
        body: Option<Value>,
        _end: Option<Instant>,
    ) -> Result<Value, String> {
        self.call(verb, body)
    }
    /// `call_before`, saying also whether a failed request had left this host. A transport
    /// that cannot tell reports it as sent.
    fn send(
        &self,
        verb: &str,
        body: Option<Value>,
        end: Option<Instant>,
    ) -> Result<Value, CallError> {
        self.call_before(verb, body, end)
            .map_err(|error| CallError {
                sent: true,
                fault: false,
                error,
            })
    }
    /// The login that claims, when it is not the one that reads.
    fn claimant(&self) -> Option<&dyn Transport> {
        None
    }
}
/// A request that got no usable reply.
pub struct CallError {
    pub sent: bool,
    /// An unsent request that a definite local fault stopped, not a deadline or the network.
    pub fault: bool,
    pub error: String,
}

const PREFIX: &str = "attempt-";
const VERB: &str = "feeder_backoff?fmt=json";
/// Reasons the spawner gives when the host or provider has no room for a start.
const CAPACITY: [&str; 8] = [
    "host_memory_floor",
    "memory:",
    "host_load",
    "disk_low",
    "cargo_target_cap",
    "quota",
    "queue",
    "seat_leg_limited",
];

/// Where the attempt's dispatch stands. From the first request on a writer may be running,
/// until the Keeper refuses the grant or a verified run record ends it.
#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Dispatch {
    /// Nothing was sent yet, or the Keeper refused the grant.
    Unsent,
    /// The deadline or the network stopped the request before it was sent.
    StoppedCapacity,
    /// A proven local fault stopped the request before it was sent: the start failed.
    StoppedLocalFault,
    /// A request left this host and no answer settled it; a record without a state reads so.
    #[default]
    Unanswered,
    Granted,
}

/// One reservation, kept until the Keeper confirms its settlement.
#[derive(Deserialize, Serialize)]
struct Attempt {
    attempt: String,
    members: BTreeMap<String, u64>,
    status: Option<String>,
    run_id: Option<String>,
    #[serde(default)]
    dispatch: Dispatch,
    outcome: Option<String>,
    #[serde(default)]
    reason: String,
}

impl Attempt {
    /// The one question every reader asks before it treats the launch as writer-free.
    fn may_run(&self) -> bool {
        !matches!(
            self.dispatch,
            Dispatch::Unsent | Dispatch::StoppedCapacity | Dispatch::StoppedLocalFault
        )
    }
}

fn post(keeper: &dyn Transport, body: Value, end: Option<Instant>) -> Result<Value, String> {
    keeper.call_before(VERB, Some(body), end)
}

/// A run without a finished success is a failed start unless capacity refused it.
pub fn classify(run: &Value) -> (&'static str, String) {
    let status = run["status"].as_str().unwrap_or_default();
    if matches!(status, "completed" | "succeeded")
        && run["exit_code"].as_i64().unwrap_or(0) == 0
        && run["terminal_outcome"] != "blocked_no_diff"
    {
        return ("success", String::new());
    }
    let fields = ["reason", "error", "overflow_reason"].map(|name| run[name].as_str());
    // A quota stop inside a run is a start that ran; only an admission refusal is capacity.
    let ran_out = run["quota_limited"].is_object()
        || fields
            .into_iter()
            .flatten()
            .any(|text| text.starts_with("quota_limited:"));
    // A finished run's free text may quote a marker; there only a leading one counts.
    let refused = status == "refused";
    let capacity = !ran_out
        && (status == "limited"
            || fields.into_iter().flatten().any(|text| {
                writer_capacity_reason(text).is_some()
                    || refused
                        && text
                            .split_whitespace()
                            .any(|part| writer_capacity_reason(part).is_some())
                    || CAPACITY
                        .iter()
                        .any(|marker| text.starts_with(marker) || refused && text.contains(marker))
            }));
    let first = fields.into_iter().flatten().next().unwrap_or(status);
    let reason = run["error"]
        .as_str()
        .filter(|text| capacity && writer_capacity_reason(text).is_some())
        .unwrap_or(first);
    (
        if capacity { "capacity" } else { "failure" },
        redacted(reason),
    )
}

pub fn redacted(reason: &str) -> String {
    crate::redact::redact(reason)
        .replace(char::is_control, " ")
        .chars()
        .take(200)
        .collect()
}

fn path(state: &Path, attempt: &str) -> PathBuf {
    state.join(format!("{PREFIX}{attempt}.json"))
}

fn save(state: &Path, record: &Attempt) -> Result<(), String> {
    let text = serde_json::to_vec(record).map_err(|_| "cannot encode the feeder attempt")?;
    crate::atomic_replace::write(&path(state, &record.attempt), &text)
        .map_err(|_| "cannot save the feeder attempt".into())
}

fn saved(state: &Path) -> Vec<Attempt> {
    let Ok(entries) = std::fs::read_dir(state) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(PREFIX))
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .filter_map(|text| serde_json::from_slice(&text).ok())
        .collect()
}

/// Name the runs [`reconcile`] may judge: those of the starts without an outcome, by their run
/// id or their status file.
pub fn want_open_starts(state: &Path, wanted: &mut Wanted) {
    for start in saved(state)
        .into_iter()
        .filter(|start| start.outcome.is_none())
    {
        wanted.ids.extend(start.run_id);
        wanted.status_paths.extend(start.status);
    }
}

/// A granted attempt needs a fresh Keeper snapshot before an absent run can be reconciled.
pub fn may_release_without_run(state: &Path) -> bool {
    saved(state)
        .iter()
        .any(|record| record.outcome.is_none() && record.dispatch == Dispatch::Granted)
}

/// An owner has budget work to settle for this run directory.
pub fn has_attempt(state: &Path) -> bool {
    !saved(state).is_empty()
}

fn members(claims: &BTreeMap<String, u64>) -> Vec<Value> {
    claims
        .iter()
        .map(|(key, epoch)| json!({"key":key,"epoch":epoch}))
        .collect()
}

/// Reserve one start of every member, or none. The returned rows name the members held back.
pub fn reserve(
    keeper: &dyn Transport,
    state: &Path,
    host: &str,
    claims: &BTreeMap<String, u64>,
    end: Option<Instant>,
) -> Result<Vec<Value>, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seed = json!([host, claims, now.to_string(), std::process::id()]).to_string();
    let attempt = Sha256::digest(seed.as_bytes())[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    // Saved first: a lost reply must still be recoverable after a restart.
    save(
        state,
        &Attempt {
            attempt: attempt.clone(),
            members: claims.clone(),
            status: None,
            run_id: None,
            dispatch: Dispatch::Unsent,
            outcome: None,
            reason: String::new(),
        },
    )?;
    let reply = post(
        keeper,
        json!({"op":"reserve","attempt":attempt,"host":host,"members":members(claims)}),
        end,
    )?;
    if reply["granted"] == true {
        return Ok(Vec::new());
    }
    // A row naming no claimed member would leave the batch as it is, to be claimed again.
    let claimed = |row: &Value| {
        row["item_key"]
            .as_str()
            .is_some_and(|key| claims.contains_key(key))
    };
    let refusals = reply["refusals"]
        .as_array()
        .filter(|rows| !rows.is_empty() && rows.iter().all(claimed))
        .cloned()
        .ok_or("keeper feeder_backoff reservation reply is incomplete")?;
    let _ = std::fs::remove_file(path(state, &attempt));
    Ok(refusals)
}

/// The claims' launch ended without a run: settle it once.
pub fn abandon(
    keeper: &dyn Transport,
    state: &Path,
    claims: &BTreeMap<String, u64>,
    outcome: (&str, String),
    end: Option<Instant>,
) {
    if let Some(record) = abandoned(state, claims, outcome) {
        if let Err(error) = save(state, &record) {
            eprintln!("feeder start budget: {error}");
        }
        settle(keeper, state, &record, false, end);
    }
}

/// Save the no-run outcome without contacting Keeper, so claim release can use its deadline.
pub fn record_abandon(
    state: &Path,
    claims: &BTreeMap<String, u64>,
    outcome: (&str, String),
) -> Result<(), String> {
    abandoned(state, claims, outcome).map_or(Ok(()), |record| save(state, &record))
}

/// Keep the first reason and prefer an already proven failure over a later cutoff.
fn abandoned(
    state: &Path,
    claims: &BTreeMap<String, u64>,
    (outcome, reason): (&str, String),
) -> Option<Attempt> {
    let mut record = saved(state).into_iter().find(|record| {
        record.members == *claims && (record.outcome.is_none() || !record.may_run())
    })?;
    let proven = record.outcome.as_deref() == Some("failure")
        || record.dispatch == Dispatch::StoppedLocalFault;
    record.outcome = Some(if proven { "failure" } else { outcome }.into());
    if record.reason.is_empty() {
        record.reason = reason;
    }
    Some(record)
}

/// Keep the admitted run's identity with its attempt for reconciliation.
pub fn admitted(state: &Path, claims: &BTreeMap<String, u64>, run: &Value) {
    let found = saved(state)
        .into_iter()
        .find(|record| record.members == *claims && record.may_run() && record.outcome.is_none());
    if let Some(mut record) = found {
        record.run_id = run["run_id"].as_str().map(str::to_owned);
        if let Err(error) = save(state, &record) {
            eprintln!("feeder start budget: {error}");
        }
    }
}

/// Record the outcome and drop the attempt once the Keeper confirms every member.
fn finish(
    keeper: &dyn Transport,
    state: &Path,
    mut record: Attempt,
    outcome: &str,
    reason: &str,
    end: Option<Instant>,
) {
    record.outcome = Some(outcome.into());
    record.reason = reason.into();
    if let Err(error) = save(state, &record) {
        eprintln!("feeder start budget: {error}");
    }
    settle(keeper, state, &record, false, end);
}

fn settle(
    keeper: &dyn Transport,
    state: &Path,
    record: &Attempt,
    abandoned: bool,
    end: Option<Instant>,
) {
    let confirmed = record.members.keys().all(|key| {
        let body = json!({"op":"settle","attempt":record.attempt,"key":key,
            "outcome":record.outcome.as_deref().unwrap_or("capacity"),
            "reason":record.reason,"abandoned":abandoned});
        match post(keeper, body, end) {
            Ok(reply) => reply["settled"] == true || reply["known"] == false,
            Err(error) => {
                eprintln!("feeder start budget settlement pending: {key}: {error}");
                false
            }
        }
    });
    if confirmed {
        let _ = std::fs::remove_file(path(state, &record.attempt));
    }
}
