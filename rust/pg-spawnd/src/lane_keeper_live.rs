//! Verify saved writer lease epochs against live Keeper claims.
use super::{leased, live_claim};
use serde_json::Value;
use std::{path::Path, time::Instant};

/// Confirm every run-bound ordinary writer lease immediately before push.
pub fn confirm_single_publication(path: &Path, run: &str, tools: &str) -> Result<(), String> {
    let record = crate::record_file::read_json(path).map_err(|error| format!("{error:?}"))?;
    if record["keeper_run_claims"] != true {
        return Ok(());
    }
    if record["run_id"] != run {
        return Err("Keeper lease record names a different writer run".into());
    }
    let epochs = single_epochs(path, &record)?;
    for (key, epoch) in epochs {
        confirm_live_grant(&key, None, epoch, Some(run), tools, None)?;
    }
    Ok(())
}

/// Read all locally acquired epochs of a run-bound ordinary writer.
pub fn single_epochs(
    path: &Path,
    record: &Value,
) -> Result<std::collections::BTreeMap<String, u64>, String> {
    let file = path.with_file_name(crate::lane_claim::FILE);
    let saved = crate::record_file::read_json(&file)
        .map_err(|error| format!("Keeper lease record could not be read: {error:?}"))?;
    let mut epochs = crate::lane_claim::presented(&saved).map_err(|error| error.message)?;
    if let Some(keys) = record.get("keeper_run_claim_keys") {
        let keys: std::collections::BTreeSet<String> = serde_json::from_value(keys.clone())
            .map_err(|_| "Keeper lease record has invalid run-bound keys")?;
        if keys.iter().any(|key| !epochs.contains_key(key)) {
            return Err("Keeper lease record is missing an epoch for a run-bound key".into());
        }
        epochs.retain(|key, _| keys.contains(key));
    }
    if epochs.is_empty() {
        return Err("Keeper lease record has no epochs".into());
    }
    Ok(epochs)
}

/// Confirm the item, epoch, active lease and optional holder and run using live Keeper.
pub fn confirm_live_grant(
    key: &str,
    claimant: Option<&str>,
    epoch: u64,
    run: Option<&str>,
    tools: impl AsRef<std::ffi::OsStr>,
    deadline: Option<Instant>,
) -> Result<(), String> {
    let row = live_claim(key, tools, deadline)?;
    if row["error"] == "not_found" {
        return Err(format!("Keeper claim on {key}: item missing"));
    }
    if row["key"] != key || !row["state"].is_string() {
        return Err(format!("Keeper did not return the live claim on {key}"));
    }
    live_grant(Some(&row), key, claimant, epoch)?;
    if run.is_some_and(|run| row["claim_run_id"] != run) {
        return Err(format!(
            "Keeper claim on {key}: run differs from the recorded grant"
        ));
    }
    Ok(())
}

/// Require the item identity, claimant and epoch to match a currently held lease.
pub fn live_grant<'a>(
    row: Option<&'a Value>,
    key: &str,
    claimant: Option<&str>,
    epoch: u64,
) -> Result<&'a Value, String> {
    let reason = match row {
        None => "item missing",
        Some(row) if row["state"] != "claimed" => "item is no longer claimed",
        Some(row) if claimant.is_some_and(|claimant| row["claimed_by"] != claimant) => {
            "holder differs from the recorded claimant"
        }
        Some(row) if row["epoch"] != epoch => "epoch differs from the recorded grant",
        Some(row) if !leased(row) => "lease is missing or expired",
        Some(row) => return Ok(row),
    };
    Err(format!("Keeper claim on {key}: {reason}"))
}
