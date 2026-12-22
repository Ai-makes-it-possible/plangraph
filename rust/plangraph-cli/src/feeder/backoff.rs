//! The feeder side of the Keeper's per-item start budget: preview, reserve, dispatch and settle.
use super::Transport;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

const PREFIX: &str = "attempt-";
/// Reasons the spawner gives when the host or provider has no room for a start.
const CAPACITY: [&str; 9] = [
    "host_memory_floor",
    "memory:",
    "host_load",
    "disk_low",
    "cargo_target_cap",
    "quota",
    "queue",
    "no_writer_place",
    "seat_leg_limited",
];

/// One reservation, kept until the Keeper confirms its settlement.
#[derive(Deserialize, Serialize)]
struct Attempt {
    attempt: String,
    members: BTreeMap<String, u64>,
    status: Option<String>,
    run_id: Option<String>,
    dispatched: bool,
    outcome: Option<String>,
    #[serde(default)]
    reason: String,
}

fn post(keeper: &dyn Transport, body: Value, end: Option<Instant>) -> Result<Value, String> {
    keeper.call_before("feeder_backoff?fmt=json", Some(body), end)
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
    // A finished run's free text may quote a marker; there only a leading one counts.
    let refused = status == "refused";
    let capacity = status == "limited"
        || fields.into_iter().flatten().any(|text| {
            CAPACITY
                .iter()
                .any(|marker| text.starts_with(marker) || refused && text.contains(marker))
        });
    let reason = fields.into_iter().flatten().next().unwrap_or(status);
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

/// The reservation made for exactly these claims that has not launched yet.
fn pending(state: &Path, claims: &BTreeMap<String, u64>) -> Option<Attempt> {
    saved(state)
        .into_iter()
        .find(|record| record.members == *claims && !record.dispatched && record.outcome.is_none())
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
    // Saved first: a lost reply must still be recoverable after a restart.
    save(
        state,
        &Attempt {
            attempt: attempt.clone(),
            members: claims.clone(),
            status: None,
            run_id: None,
            dispatched: false,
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
    let refusals = reply["refusals"]
        .as_array()
        .filter(|rows| !rows.is_empty())
        .cloned()
        .ok_or("keeper feeder_backoff reservation reply is incomplete")?;
    let _ = std::fs::remove_file(path(state, &attempt));
    Ok(refusals)
}

/// Take the single dispatch grant of the reservation; only then may the spawner run.
pub(super) fn dispatch(
    keeper: &dyn Transport,
    state: &Path,
    claims: &BTreeMap<String, u64>,
    status: &str,
    end: Option<Instant>,
) -> Result<(), String> {
    // Callers without a reservation are outside the production tick.
    let Some(mut record) = pending(state, claims) else {
        return Ok(());
    };
    record.status = Some(status.into());
    save(state, &record)?;
    let digest = Sha256::digest(status.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let reply = post(
        keeper,
        json!({"op":"dispatch","attempt":record.attempt,"status":digest,
               "members":members(claims)}),
        end,
    );
    let error = match reply {
        Ok(reply) if reply["dispatch"] == true => {
            // Recorded after the grant: the Keeper stays authoritative about an interruption.
            record.dispatched = true;
            return save(state, &record);
        }
        Ok(reply) if reply["reason"] == "already_dispatched" => {
            return Err("start budget dispatch was already granted".into());
        }
        Ok(reply) => format!("dispatch not granted: {}", reply["reason"]),
        Err(error) => error,
    };
    finish(keeper, state, record, "failure", &redacted(&error), end);
    Err(format!("start budget dispatch failed: {error}"))
}

/// The claims' launch ended without a run: settle it once.
pub(super) fn abandon(
    keeper: &dyn Transport,
    state: &Path,
    claims: &BTreeMap<String, u64>,
    (outcome, reason): (&str, String),
    end: Option<Instant>,
) {
    let found = saved(state)
        .into_iter()
        .find(|record| record.members == *claims && record.outcome.is_none());
    if let Some(record) = found {
        finish(keeper, state, record, outcome, &reason, end);
    }
}

/// Keep the admitted run's identity with its attempt for reconciliation.
pub(super) fn admitted(state: &Path, claims: &BTreeMap<String, u64>, run: &Value) {
    let found = saved(state)
        .into_iter()
        .find(|record| record.members == *claims && record.dispatched && record.outcome.is_none());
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
            "outcome":record.outcome.as_deref().unwrap_or("failure"),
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

/// Settle outstanding attempts from the spawner's inventory. Uncertain ones stay reserved.
pub(super) fn reconcile(
    keeper: &dyn Transport,
    state: &Path,
    runs: &[Value],
    end: Option<Instant>,
) {
    for mut record in saved(state) {
        if record.outcome.is_some() {
            settle(keeper, state, &record, false, end);
            continue;
        }
        let run = runs.iter().find(|run| {
            let by_status = record.status.as_deref().is_some_and(|status| {
                run["role"] == "implement"
                    && (run["writer_status_path"] == status
                        || run["card"]["writer_status_path"] == status)
            });
            by_status
                || record.run_id.is_some() && run["run_id"].as_str() == record.run_id.as_deref()
        });
        match run {
            Some(run)
                if run["status"]
                    .as_str()
                    .is_some_and(pg_worker_core::run::record::releases_ownership) =>
            {
                let (outcome, reason) = classify(run);
                finish(keeper, state, record, outcome, &reason, end);
            }
            // No dispatch was recorded: the Keeper accepts the failure once the claim is gone.
            None if !record.dispatched => {
                record.outcome = Some("failure".into());
                record.reason = "reservation abandoned before dispatch".into();
                settle(keeper, state, &record, true, end);
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_capacity_refusals_use_no_start() {
        for (run, outcome) in [
            (json!({"status":"completed","exit_code":0}), "success"),
            (
                json!({"status":"completed","terminal_outcome":"blocked_no_diff"}),
                "failure",
            ),
            (
                json!({"status":"failed","reason":"no_commit: no new commit"}),
                "failure",
            ),
            (
                json!({"status":"failed","reason":"check_failed","error":"test quota: red"}),
                "failure",
            ),
            (
                json!({"status":"refused","reason":"host_memory_floor"}),
                "capacity",
            ),
            (
                json!({"status":"refused","reason":"no_writer_place"}),
                "capacity",
            ),
            (
                json!({"status":"refused","reason":"no_ready_host; refused: b: disk_low: free 1 GB"}),
                "capacity",
            ),
            (
                json!({"status":"failed","reason":"queue_timeout"}),
                "capacity",
            ),
            (json!({"status":"limited"}), "capacity"),
            (
                json!({"status":"refused","refusal":"SpawnRefused","error":"card names no check"}),
                "failure",
            ),
        ] {
            assert_eq!(classify(&run).0, outcome, "{run}");
        }
    }
}
