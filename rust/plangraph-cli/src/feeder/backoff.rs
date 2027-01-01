//! The feeder side of the Keeper's per-item start budget: preview, reserve, dispatch and settle.
use super::adapters::CallError;
use super::Transport;
use pg_worker_core::admission::writer_capacity_reason;
use pg_worker_core::run::ended_runs::Wanted;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub(super) mod discovery;
pub mod pick;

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
    /// Named attempts use their booked run ID as the reservation identity.
    fn named(&self) -> bool {
        pg_worker_core::run::record::valid_run_id(&self.attempt)
    }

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

/// The Keeper's read-only projection of every item with feeder history.
pub(super) fn inspect(keeper: &dyn Transport) -> Result<Value, String> {
    let view = keeper.call("feeder_backoff?fmt=json&project=plangraph", None)?;
    if !view["items"].is_object() || !view["limits"].is_object() {
        return Err("keeper feeder_backoff response lacks items or limits".into());
    }
    Ok(view)
}

/// Drop the ready items the budget holds, one skip row each.
pub(super) fn filter(ready: &mut Value, view: &Value) -> Vec<Value> {
    let mut skipped = Vec::new();
    if let Some(items) = ready["items"].as_array_mut() {
        items.retain(|item| {
            let row = &view["items"][item["key"].as_str().unwrap_or_default()];
            if row["eligible"] != false {
                return true;
            }
            skipped.push(json!({"item_key":item["key"],"reason":row["reason"],
                "next_eligible":row["next_eligible"],"count":row["count"],"streak":row["streak"]}));
            false
        });
    }
    skipped
}

/// Observed counts of the ready items with history or a start in this tick, and the would-be count.
pub(super) fn report(keys: &[String], view: &Value, tick: &Value) -> Value {
    let started = ["would_start", "started"]
        .iter()
        .filter_map(|name| tick[*name].as_array())
        .flatten()
        .flat_map(|row| {
            row["item_keys"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![row["item_key"].clone()])
        })
        .collect::<Vec<_>>();
    let mut items = serde_json::Map::new();
    for key in keys {
        let seen = &view["items"][key];
        let selected = started.iter().any(|start| start == key);
        if seen.is_null() && !selected {
            continue;
        }
        let count = seen["count"].as_u64().unwrap_or(0);
        items.insert(
            key.clone(),
            json!({"count":count,"would_be_count":count + u64::from(selected),
                "streak":seen["streak"].as_u64().unwrap_or(0),"stopped":seen["stopped"],
                "next_eligible":seen["next_eligible"],"reason":seen["reason"],
                "eligible":seen["eligible"] != false}),
        );
    }
    json!({"limits":view["limits"],"items":items})
}

/// A run without a finished success is a failed start unless capacity refused it.
pub(super) fn classify(run: &Value) -> (&'static str, String) {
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

pub(super) fn redacted(reason: &str) -> String {
    pg_worker_core::redact::redact(reason)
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
    crate::atomic::write(&path(state, &record.attempt), &text)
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
pub(super) fn want_open_starts(state: &Path, wanted: &mut Wanted) {
    for start in saved(state)
        .into_iter()
        .filter(|start| start.outcome.is_none())
    {
        wanted.ids.extend(start.run_id);
        wanted.status_paths.extend(start.status);
    }
}

fn members(claims: &BTreeMap<String, u64>) -> Vec<Value> {
    claims
        .iter()
        .map(|(key, epoch)| json!({"key":key,"epoch":epoch}))
        .collect()
}

/// Reserve one start of every member, or none. The returned rows name the members held back.
pub(super) fn reserve(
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
    reserve_attempt(keeper, state, host, claims, end, &attempt)
}

/// Reserve this attempt against the granted Keeper epochs for its entire roster.
fn reserve_attempt(
    keeper: &dyn Transport,
    state: &Path,
    host: &str,
    claims: &BTreeMap<String, u64>,
    end: Option<Instant>,
    attempt: &str,
) -> Result<Vec<Value>, String> {
    // Saved first: a lost reply must still be recoverable after a restart.
    save(
        state,
        &Attempt {
            attempt: attempt.into(),
            members: claims.clone(),
            status: None,
            run_id: None,
            dispatch: Dispatch::Unsent,
            outcome: None,
            reason: String::new(),
        },
    )?;
    request_reservation(keeper, state, host, claims, end, attempt)
}

/// Request or replay an unsent reservation using its saved identity.
fn request_reservation(
    keeper: &dyn Transport,
    state: &Path,
    host: &str,
    claims: &BTreeMap<String, u64>,
    end: Option<Instant>,
    attempt: &str,
) -> Result<Vec<Value>, String> {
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
    let _ = std::fs::remove_file(path(state, attempt));
    Ok(refusals)
}

/// Take the single dispatch grant of the reservation; only then may the spawner run.
/// `may_own` is set when a request for this attempt may have led to a writer.
pub(super) fn dispatch(
    keeper: &dyn Transport,
    state: &Path,
    claims: &BTreeMap<String, u64>,
    status: &str,
    end: Option<Instant>,
    may_own: &mut bool,
) -> io::Result<()> {
    let found = saved(state)
        .into_iter()
        .find(|record| !record.named() && record.members == *claims && record.outcome.is_none());
    dispatch_attempt(keeper, state, found, status, end, may_own)
}

/// Take and persist the dispatch grant of the selected reservation.
fn dispatch_attempt(
    keeper: &dyn Transport,
    state: &Path,
    found: Option<Attempt>,
    status: &str,
    end: Option<Instant>,
    may_own: &mut bool,
) -> io::Result<()> {
    if found.as_ref().is_some_and(Attempt::may_run) {
        // Never asked twice: the first request keeps its status path.
        *may_own = true;
        return Err(io::Error::other(
            "start budget dispatch was already requested",
        ));
    }
    let unsent = |reason: String| io::Error::other(super::receipts::NotSent(reason));
    if end.is_some_and(|end| Instant::now() >= end) {
        return Err(unsent("tick_deadline".into()));
    }
    let Some(mut record) = found else {
        // A record nothing can read rules no writer out.
        *may_own = true;
        return Err(io::Error::other(
            "start budget reservation is missing or unreadable",
        ));
    };
    record.status = Some(status.into());
    record.dispatch = Dispatch::Unanswered;
    save(state, &record).map_err(io::Error::other)?;
    let digest = Sha256::digest(status.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let body = json!({"op":"dispatch","attempt":record.attempt,"status":digest,
                      "members":members(&record.members)});
    let reply = keeper.send(VERB, Some(body), end);
    let (answer, failure) = match reply {
        Ok(reply) if reply["dispatch"] == true => {
            record.dispatch = Dispatch::Granted;
            return save(state, &record).map_err(io::Error::other);
        }
        Ok(reply) => {
            let answer = match reply["reason"].as_str() {
                Some("already_settled") => Dispatch::Unsent,
                Some("already_dispatched") => Dispatch::Granted,
                _ => Dispatch::Unanswered,
            };
            let failure = format!("start budget dispatch not granted: {}", reply["reason"]);
            (answer, failure)
        }
        Err(CallError {
            sent: false,
            fault,
            error,
        }) => {
            record.dispatch = if fault {
                Dispatch::StoppedLocalFault
            } else {
                Dispatch::StoppedCapacity
            };
            let reason = format!("start budget dispatch not sent: {error}");
            record.reason = redacted(&reason);
            // An unwritten stop changes nothing here: unproven, the attempt settles as capacity.
            if let Err(error) = save(state, &record) {
                eprintln!("feeder start budget: {error}");
            }
            return Err(if fault {
                io::Error::other(reason)
            } else {
                unsent(reason)
            });
        }
        Err(CallError { error, .. }) => {
            let failure = format!("start budget dispatch failed: {error}");
            // A refusal code is the Keeper's answer; any other failure leaves the request open.
            let answer = if error.starts_with("item_refused:") {
                // The refusal proves a failed start, so it is stored with the state.
                record.outcome = Some("failure".into());
                record.reason = redacted(&failure);
                Dispatch::Unsent
            } else {
                Dispatch::Unanswered
            };
            (answer, failure)
        }
    };
    record.dispatch = answer;
    *may_own = record.may_run();
    // A failed write must not take the place of the reason the dispatch failed for.
    if let Err(error) = save(state, &record) {
        eprintln!("feeder start budget: {error}");
    }
    // Only a refusal has an outcome by now.
    Err(if record.outcome.is_some() {
        io::Error::other(super::receipts::Refused(failure))
    } else {
        io::Error::other(failure)
    })
}

/// The claims' launch ended without a run: settle it once.
pub(super) fn abandon(
    keeper: &dyn Transport,
    state: &Path,
    claims: &BTreeMap<String, u64>,
    (outcome, reason): (&str, String),
    end: Option<Instant>,
) {
    let found = saved(state).into_iter().find(|record| {
        !record.named()
            && record.members == *claims
            && (record.outcome.is_none() || !record.may_run())
    });
    if let Some(record) = found {
        // A stored proof of failure outranks how the error reads after the launch cutoff.
        let proven = record.outcome.as_deref() == Some("failure")
            || record.dispatch == Dispatch::StoppedLocalFault;
        let outcome = if proven { "failure" } else { outcome };
        // The reason stored with a stop or a refusal is the first one; a later reading is not.
        let reason = if record.reason.is_empty() {
            reason
        } else {
            record.reason.clone()
        };
        finish(keeper, state, record, outcome, &reason, end);
    }
}

/// Keep the admitted run's identity with its attempt for reconciliation.
pub(super) fn admitted(state: &Path, claims: &BTreeMap<String, u64>, run: &Value) {
    let found = saved(state).into_iter().find(|record| {
        !record.named() && record.members == *claims && record.may_run() && record.outcome.is_none()
    });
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

/// Whether the Keeper holds none of these claims any longer: each item is claimed at another
/// epoch or not at all, or its lease is over.
fn lapsed(members: &BTreeMap<String, u64>, snapshot: &Value) -> bool {
    let now = chrono::Utc::now();
    let over = |row: &Value| {
        row["lease_until"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| at < now)
    };
    members.iter().all(|(key, epoch)| {
        snapshot["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["key"].as_str() == Some(key))
            .is_some_and(|row| row["state"] != "claimed" || row["epoch"] != *epoch || over(row))
    })
}

/// Settle outstanding attempts from the spawner's inventory. Uncertain ones stay reserved while
/// their claim holds. `snapshot` is given when every record of this computer was read: then a
/// dispatched start without any run record is given back once its claims have lapsed.
pub(super) fn reconcile(
    keeper: &dyn Transport,
    state: &Path,
    runs: &[Value],
    snapshot: Option<&Value>,
    end: Option<Instant>,
) {
    for mut record in saved(state) {
        if record.outcome.is_some() {
            settle(keeper, state, &record, false, end);
            continue;
        }
        // Native registration owns a named attempt that never ran; the proven end of a run it
        // started settles the reservation here, so the item does not stay blocked.
        if record.named() {
            if let Some(Some(run)) = proven_run(&record, runs) {
                let (outcome, reason) = classify(run);
                finish(keeper, state, record, outcome, &reason, end);
            }
            continue;
        }
        match proven_run(&record, runs) {
            Some(Some(run)) => {
                let (outcome, reason) = classify(run);
                finish(keeper, state, record, outcome, &reason, end);
            }
            Some(None) => (),
            // Only the Keeper can say that no grant was given; it refuses to abandon one.
            None if record.dispatch != Dispatch::Granted => {
                // The stored stop decides; without a proven fault the start is given back.
                let outcome = if record.dispatch == Dispatch::StoppedLocalFault {
                    "failure"
                } else {
                    "capacity"
                };
                record.outcome = Some(outcome.into());
                if record.reason.is_empty() {
                    record.reason = "reservation abandoned before dispatch".into();
                }
                settle(keeper, state, &record, true, end);
            }
            None if snapshot.is_some_and(|snapshot| lapsed(&record.members, snapshot)) => {
                for (key, epoch) in &record.members {
                    let body = json!({"key":key,"epoch":epoch});
                    // The claim may be gone already; the Keeper then refuses, which is as good.
                    if let Err(error) = keeper.call_before("release?fmt=json", Some(body), end) {
                        eprintln!("feeder claim of a start without a run: {key}: {error}");
                    }
                }
                let reason = "no run record before the claim lease ended";
                finish(keeper, state, record, "capacity", reason, end);
            }
            None => (),
        }
    }
}

/// The verified end of the attempt's launch: `None` when the inventory lists no run of it,
/// `Some(None)` while an end is not proven or its runs do not end in one.
fn proven_run<'a>(record: &Attempt, runs: &'a [Value]) -> Option<Option<&'a Value>> {
    let members: BTreeSet<&str> = record.members.keys().map(String::as_str).collect();
    let status = record.status.as_deref();
    let admitted = record.run_id.as_deref();
    let bound = |run: &Value, id| super::receipts::bound(run, &members, status, id);
    let mut heads: Vec<&Value> = runs
        .iter()
        .filter(|run| run["run_id"].as_str() == admitted && bound(run, admitted))
        .collect();
    if heads.is_empty() {
        heads = runs.iter().filter(|run| bound(run, None)).collect();
    }
    let mut ends = heads.iter().map(|head| {
        last_run(runs, head, |run| bound(run, None)).filter(|run| {
            super::receipts::proven_end(run)
                && run["status"]
                    .as_str()
                    .is_some_and(pg_worker_core::run::record::releases_ownership)
        })
    });
    let first = ends.next()?;
    Some(first.filter(|first| ends.all(|end| end == Some(*first))))
}

/// The run a chain of hand-offs ends in; `None` while a link is unreadable or its child is
/// not listed as a run of this launch.
fn last_run<'a>(
    runs: &'a [Value],
    mut run: &'a Value,
    bound: impl Fn(&Value) -> bool,
) -> Option<&'a Value> {
    for _ in runs {
        let Some(child) = super::receipts::continuation(run).ok()? else {
            return Some(run);
        };
        run = runs
            .iter()
            .find(|next| next["run_id"] == child)
            .filter(|next| bound(next))?;
    }
    None
}

#[cfg(test)]
mod tests;
