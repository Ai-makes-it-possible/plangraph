//! Validate Keeper lease ownership at the boundaries that consume a saved grant.
use super::{claim_snapshot_with, live_claim};
use crate::lane_claim::{check_claim_binding, leased};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    ffi::OsStr,
    process::Command,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LiveGrant {
    pub key: String,
    pub claimant: Option<String>,
    pub epoch: u64,
    pub run_id: Option<String>,
    #[serde(default)]
    pub allow_legacy: bool,
}

impl LiveGrant {
    /// Match the exact item, holder and epoch against a current claim projection.
    pub fn check_lease(&self, row: &Value) -> Result<(), String> {
        let holder = row["claimed_by"].as_str().filter(|name| !name.is_empty());
        let reason = if row["error"] == "not_found" || row["key"] != self.key {
            "item missing or differs from the recorded grant"
        } else if row["state"] != "claimed" {
            "item is no longer claimed"
        } else if holder.is_none()
            || self
                .claimant
                .as_deref()
                .is_some_and(|name| Some(name) != holder)
        {
            "holder differs from the recorded claimant"
        } else if self.epoch == 0 || row["epoch"] != self.epoch {
            "epoch differs from the recorded grant"
        } else if !leased(row) {
            "lease is missing or expired"
        } else {
            return Ok(());
        };
        Err(format!("Keeper claim on {}: {reason}", self.key))
    }

    /// Check the optional run binding from the authoritative item response.
    pub fn check(&self, row: &Value) -> Result<(), String> {
        self.check_lease(row)?;
        let missing = row.get("claim_run_id").is_none();
        if (missing && self.run_id.is_some() && !self.allow_legacy)
            || check_claim_binding(row, self.run_id.as_deref()).is_err()
        {
            return Err(format!(
                "Keeper claim on {}: run differs from the recorded grant",
                self.key
            ));
        }
        Ok(())
    }
}

/// Check run bindings and fence a multi-item publication against one final lease snapshot.
pub fn confirm_grants(grants: &[LiveGrant], tools: &OsStr) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut observed = Vec::new();
    for grant in grants {
        let row = live_claim(&grant.key, tools, Some(deadline))?;
        grant.check(&row)?;
        observed.push(row);
    }
    confirm_observed(grants, &observed, tools, deadline)
}

/// Confirm that a set of already verified item responses still represents one live roster.
pub fn confirm_observed(
    grants: &[LiveGrant],
    observed: &[Value],
    tools: &OsStr,
    deadline: Instant,
) -> Result<(), String> {
    if grants.len() != observed.len() {
        return Err("Keeper claim observations do not match the saved grants".into());
    }
    if let [_, _, ..] = grants {
        let mut curl = Command::new("curl");
        curl.env("PATH", tools);
        let snapshot = claim_snapshot_with(curl, deadline)?;
        let rows = snapshot["items"]
            .as_array()
            .ok_or("Keeper claim snapshot missing items")?;
        for (grant, before) in grants.iter().zip(observed) {
            let mut matching = rows.iter().filter(|row| row["key"] == grant.key);
            let row = matching
                .next()
                .ok_or_else(|| format!("Keeper claim on {}: item missing", grant.key))?;
            grant.check_lease(row)?;
            // Keeper records the run at acquisition of the epoch. The snapshot
            // must still show the holder and revision observed with that binding.
            if matching.next().is_some()
                || row["claimed_by"] != before["claimed_by"]
                || !row["updated_at"].is_string()
                || row["updated_at"] != before["updated_at"]
            {
                return Err(format!(
                    "Keeper claim on {}: changed during publication",
                    grant.key
                ));
            }
        }
    }
    Ok(())
}
