//! Settle a terminal receipt against the feeder's durable launch evidence.
use super::{continuation, proven_end, roster, write_admission};
use crate::feeder::adapters::{release_before, Transport};
use pg_worker_core::{
    admission::{writer_capacity_reason, CPU_LOAD, CPU_SHORT, NO_WRITER_PLACE},
    run::record::{valid_item_key, valid_run_id},
    run::review_signal::is_origin_copy,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path, time::Instant};

/// Select a single owner even when its mirror is listed. Competing owner rows stay ambiguous.
fn unique_run<'a>(runs: &'a [Value], id: &str) -> Option<&'a Value> {
    let same = || runs.iter().filter(|run| run["run_id"] == id);
    let mut owners = same().filter(|run| !is_origin_copy(run));
    if let Some(owner) = owners.next() {
        return owners.next().is_none().then_some(owner);
    }
    let mut mirrors = same();
    let first = mirrors.next()?;
    mirrors.next().is_none().then_some(first)
}

/// A completed queue hands off to its one named receiver, which can still be starting.
pub(super) fn terminal_run<'a>(receipt: &'a Value, runs: &'a [Value]) -> Option<(&'a Value, bool)> {
    let id = receipt["run_id"].as_str().filter(|id| !id.is_empty())?;
    let Some(mut run) = unique_run(runs, id) else {
        return (receipt["status"] == "refused"
            && receipt["receiver_capacity_refused"].is_object()
            && !runs.iter().any(|row| row["run_id"] == id))
        .then_some((receipt, false));
    };
    let handoff = receipt["status"] == "queued"
        && receipt["run_kind"] == "native-codex"
        && run["status"] == "completed";
    if handoff {
        let members = roster(&receipt["item_keys"], &receipt["item_key"])?;
        if run["role"] != "implement"
            || run["run_kind"] != "native-codex"
            || !run["ended"].is_number()
            || !run["queue_position"].is_u64()
            || !run["continuation_run_id"].is_null()
            || roster(&run["item_keys"], &run["item_key"]).as_ref() != Some(&members)
        {
            return None;
        }
        let child = continuation(run).ok()??;
        if child == id || !valid_run_id(id) || !valid_run_id(child) {
            return None;
        }
        let receiver = unique_run(runs, child).filter(|row| {
            row["role"] == run["role"]
                && row["run_kind"] == run["run_kind"]
                && roster(&row["item_keys"], &row["item_key"]).as_ref() == Some(&members)
        })?;
        let running = receiver["status"] == "running" && receiver["ended"].is_null();
        if is_origin_copy(receiver) && running {
            return Some((run, false));
        }
        run = receiver;
    }
    run["status"]
        .as_str()
        .is_some_and(pg_worker_core::run::record::releases_ownership)
        .then_some((run, handoff))
}

/// Preserve the complete receiver refusal with the original launch card and pending grants.
pub(in crate::feeder) fn retain_receiver_refusal(
    path: &Path,
    run: &Value,
    claims: &BTreeMap<String, u64>,
) -> bool {
    if !receiver_refused(path, run, run, &json!(claims)) {
        return false;
    }
    if let Err(error) = write_admission(path, run, claims) {
        eprintln!(
            "feeder receiver refusal receipt could not be saved: {}",
            error.kind()
        );
    }
    true
}

/// Match an unreserved terminal receiver to the original card and the feeder's pending epochs.
fn receiver_refused(path: &Path, receipt: &Value, run: &Value, epochs: &Value) -> bool {
    let Ok(card) = pg_worker_core::run::record_file::read_json(&path.with_file_name("card.json"))
    else {
        return false;
    };
    let Some(members) = roster(&receipt["item_keys"], &receipt["item_key"]) else {
        return false;
    };
    let code = run["reason"].as_str().and_then(writer_capacity_reason);
    let exit = match code {
        Some(CPU_LOAD | CPU_SHORT) => 3,
        Some(_) => 8,
        None => return false,
    };
    let Some(status) = card["writer_status_path"]
        .as_str()
        .filter(|path| !path.is_empty())
    else {
        return false;
    };
    matches!(
        receipt["status"].as_str(),
        Some("queued" | "running" | "unknown" | "refused")
    ) && run["run_id"].as_str().is_some_and(valid_run_id)
        && run["status"] == "refused"
        && run["run_kind"] == "native-codex"
        && run["origin_receipt"] != true
        && run["overflow_remote"] != true
        && run["reason"] == run["error"]
        && run["exit_code"] == exit
        && run["ended"].is_number()
        && proven_end(run)
        && verified_adapter_stamp(run)
        && [
            "pid",
            "pid_start",
            "session_id",
            "batch_steps_file",
            "cargo_build",
            "drive_reservation",
        ]
        .into_iter()
        .all(|field| run[field].is_null())
        && run["writer_status_path"] == status
        && run["role"] == "implement"
        && roster(&run["item_keys"], &run["item_key"]).as_ref() == Some(&members)
        && roster(&card["item_keys"], &card["item_key"]).as_ref() == Some(&members)
        && run["receiver_capacity_refused"] == card["claim_epochs"]
        && card["claim_epochs"].as_object().is_some_and(|original| {
            original.len() == members.len()
                && original.iter().all(|(key, epoch)| {
                    valid_item_key(key)
                        && members.contains(key.as_str())
                        && epoch.as_u64().is_some_and(|epoch| epoch > 0)
                })
        })
        && epochs.as_object().is_some_and(|pending| {
            pending
                .iter()
                .all(|(key, epoch)| card["claim_epochs"].get(key) == Some(epoch))
        })
}

/// A supervisor stamp identifies the adapter only when the receiver pinned the same pair.
fn verified_adapter_stamp(run: &Value) -> bool {
    let adapter = &run["receiver_refusal_adapter"];
    if adapter.is_null() {
        return run["supervisor_pid"].is_null() && run["supervisor_pid_start"].is_null();
    }
    ["pid", "start"]
        .into_iter()
        .zip(["supervisor_pid", "supervisor_pid_start"])
        .all(|(field, stamp)| {
            adapter[field].as_u64().is_some_and(|value| value > 0) && adapter[field] == run[stamp]
        })
}

/// Decide whether a terminal run's association can be pruned. A failed Keeper request
/// leaves that claim in the receipt for the next tick.
pub(super) fn terminal_settled(
    path: &Path,
    receipt: &Value,
    run: &Value,
    handoff: bool,
    keeper: &impl Transport,
    end: Instant,
) -> bool {
    let Some(epochs) = receipt.get("claim_epochs") else {
        // Legacy receipts identify the run but do not authorize any epoch release.
        return true;
    };
    let capacity = (receipt["status"] == "refused"
        && receipt["receiver_capacity_refused"].is_object())
        || !run["receiver_capacity_refused"].is_null()
        || (run["status"] == "refused"
            && run["reason"]
                .as_str()
                .and_then(writer_capacity_reason)
                .is_some());
    if receipt["status"] == "queued"
        && receipt["run_kind"] == "native-codex"
        && run["run_kind"] == "native-codex"
        && receipt["queue_position"].is_u64()
        && receipt["queue_position"] == run["queue_position"]
        && run["status"] == "refused"
        && run["reason"] == NO_WRITER_PLACE
        && run["receiver_capacity_refused"].is_null()
        && run["ended"].is_number()
        && proven_end(run)
    {
        return true;
    }
    if handoff && !proven_end(run) {
        return false;
    }
    if capacity {
        if !receiver_refused(path, receipt, run, epochs) {
            return false;
        }
    } else if handoff
        || run["status"] != "failed"
        || !run["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("no_commit:"))
    {
        return true;
    } else if run["role"] != "implement" || !run["ended"].is_number() || run["exit_code"] != 7 {
        return false;
    }

    let Ok(mut claims) = serde_json::from_value::<BTreeMap<String, u64>>(epochs.clone()) else {
        eprintln!("feeder claim cleanup: invalid epochs for {}", run["run_id"]);
        return false;
    };
    let total = claims.len();
    claims.retain(|key, epoch| {
        if Instant::now() >= end {
            return true;
        }
        let result = if capacity {
            return_receiver_epoch(keeper, key, *epoch, end)
        } else {
            release_before(keeper, key, *epoch, Some(end))
        };
        match result {
            Ok(()) => false,
            // A replay after a release or a new claim has no effect on the new owner.
            Err(error)
                if matches!(
                    error.as_str(),
                    "item_refused:bad_state" | "item_refused:epoch_stale"
                ) =>
            {
                false
            }
            Err(error) => {
                eprintln!("feeder claim cleanup: {} {key}: {error}", run["run_id"]);
                true
            }
        }
    });
    if claims.is_empty() && !capacity {
        return true;
    }
    if claims.len() < total && write_admission(path, receipt, &claims).is_err() {
        eprintln!(
            "feeder claim cleanup: could not save progress for {}",
            run["run_id"]
        );
        return false;
    }
    claims.is_empty()
}

/// Retire only an acknowledged release or a grant that Keeper shows has been superseded.
fn return_receiver_epoch(
    keeper: &impl Transport,
    key: &str,
    epoch: u64,
    end: Instant,
) -> Result<(), String> {
    let now = Instant::now();
    let release_end = now + end.saturating_duration_since(now) / 2;
    let result = keeper.call_before(
        "release?fmt=json",
        Some(json!({"key":key,"epoch":epoch})),
        Some(release_end),
    );
    let error = match result {
        Ok(row) if row["key"] == key && row["error"].is_null() => return Ok(()),
        Ok(_) => "Keeper release did not acknowledge the item".into(),
        Err(error) => error,
    };
    if !matches!(
        error.as_str(),
        "item_refused:bad_state" | "item_refused:epoch_stale"
    ) && Instant::now() < end
        && keeper
            .call_before(&format!("show?fmt=json&key={key}"), None, Some(end))
            .is_ok_and(|row| {
                row["key"] == key
                    && row["error"].is_null()
                    && row["epoch"].as_u64().is_some_and(|seen| seen > epoch)
            })
    {
        return Ok(());
    }
    Err(error)
}
