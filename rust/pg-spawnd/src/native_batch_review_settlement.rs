//! Local run evidence that can release a batch reader's launch.
use super::{super::review_group, UNRESOLVED};
use pg_worker_core::run::record::{is_terminal_status, valid_run_id};
use serde_json::Value;
use std::{fs, path::Path};

/// A refused legacy launch can lack an end time. A started reader must prove it ended.
fn settled(row: &Value) -> bool {
    row["status"].as_str().is_some_and(is_terminal_status)
        && (row["survivors"].is_null() || row["survivors"].as_array().is_some_and(Vec::is_empty))
        && (row["ended"].is_number()
            || (row.get("ended").is_none()
                && row["pid"].is_null()
                && row["job_id"].is_null()
                && row["supervisor_pid"].is_null()))
        && row["reason"] != "kill_incomplete"
}

/// Hold a group until every seat has released its process.
fn group_settled(row: &Value) -> bool {
    !review_group::live(row)
        && review_group::seats(row).is_ok_and(|seats| seats.iter().all(settled))
}

/// Search only by the ticket's unique card identity, including pre-checkout refusal rows.
fn find_launch(state: &Path, hash: &str) -> Result<Option<Value>, String> {
    let entries = match fs::read_dir(state.join("runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut matches = entries.filter_map(Result::ok).filter_map(|entry| {
        let id = entry.file_name().into_string().ok()?;
        if !valid_run_id(&id) {
            return None;
        }
        let row = crate::records::read_record_file(&entry.path().join("record.json")).ok()?;
        (row["run_id"] == id && row["role"] == "review" && row["card_hash"] == hash).then_some(row)
    });
    let Some(first) = matches.next() else {
        return Ok(None);
    };
    let group = group_hint(&first);
    Ok(matches
        .all(|row| group.is_some() && group == group_hint(&row))
        .then_some(first))
}

/// Forwarded and synthetic remote receipts cannot prove local process settlement.
fn local_receipt(row: &Value, local_only: bool) -> Result<(), String> {
    if row["overflow_remote"] == true
        || row["placement"]["overflow_remote"] == true
        || !row["origin_receipt"].is_null()
        || (!local_only && row["overflow_reason"].is_string())
        || row["seats"].as_array().is_some_and(|seats| {
            seats
                .iter()
                .any(|seat| local_receipt(seat, local_only).is_err())
        })
    {
        return Err(format!("{UNRESOLVED}: reader launch was forwarded"));
    }
    Ok(())
}

/// Reconcile an acknowledged or interrupted launch using only this machine's receipts.
pub(super) fn settled_launch(state: &Path, launch: &Value) -> Result<Option<Value>, String> {
    let saved = &launch["receipt"];
    let local_only = launch["local_only"] == true;
    local_receipt(saved, local_only)?;
    if saved["command_not_started"] == true {
        return Ok(Some(saved.clone()));
    }
    if let Some(id) = saved["seat_group"].as_str().or(launch["group"].as_str()) {
        if let Ok(group) = review_group::recover_group(state, id) {
            local_receipt(&group, local_only)?;
            return Ok(group_settled(&group).then_some(group));
        }
        return Ok(group_settled(saved).then(|| saved.clone()));
    }
    let hash = launch["card_hash"]
        .as_str()
        .ok_or_else(|| format!("{UNRESOLVED}: missing launch identity"))?;
    let row = if let Some(id) = saved["run_id"].as_str() {
        crate::records::read_local_record(state, id)
            .ok()
            .filter(|row| row["run_id"] == id)
    } else {
        find_launch(state, hash).map_err(|reason| format!("{UNRESOLVED}: {reason}"))?
    };
    let Some(row) = row else {
        let refused = saved["status"] == "refused"
            && saved["card_hash"] == hash
            && saved["pid"].is_null()
            && saved["job_id"].is_null()
            && settled(saved);
        return Ok(refused.then(|| saved.clone()));
    };
    local_receipt(&row, local_only)?;
    if row["role"] != "review" || row["card_hash"] != hash {
        return Err(format!(
            "{UNRESOLVED}: local receipt differs from the reader launch"
        ));
    }
    if let Some(id) = group_hint(&row) {
        let Ok(group) = review_group::recover_group(state, id) else {
            return Ok(None);
        };
        local_receipt(&group, local_only)?;
        return Ok(group_settled(&group).then_some(group));
    }
    if settled(&row) {
        let attached = review_group::attached(state, &row);
        if attached.is_ok_and(|group| {
            group.as_ref().is_none_or(|group| {
                local_receipt(group, local_only).is_ok() && group_settled(group)
            })
        }) {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

/// Both normal seats and pre-launch refusals can carry a group reservation.
fn group_hint(row: &Value) -> Option<&str> {
    row["seat_group"]
        .as_str()
        .or(row["plan"]["seat_coverage"][0]["seat_group"].as_str())
}
