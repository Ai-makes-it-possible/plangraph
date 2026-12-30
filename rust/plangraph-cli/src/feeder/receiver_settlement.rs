//! Settle a terminal receipt against the feeder's durable launch evidence.
use super::{proven_end, roster, write_admission};
use crate::feeder::adapters::{release_claim, Transport};
use pg_worker_core::{
    admission::{writer_capacity_reason, CPU_LOAD, CPU_SHORT},
    run::record::valid_run_id,
};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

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
        Some("queued" | "running" | "unknown")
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
                    members.contains(key.as_str()) && epoch.as_u64().is_some_and(|epoch| epoch > 0)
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
) -> bool {
    let Some(epochs) = receipt.get("claim_epochs") else {
        // Legacy receipts identify the run but do not authorize any epoch release.
        return true;
    };
    let capacity = !run["receiver_capacity_refused"].is_null()
        || (run["status"] == "refused"
            && run["reason"]
                .as_str()
                .and_then(writer_capacity_reason)
                .is_some());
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
        match release_claim(keeper, key, *epoch) {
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
