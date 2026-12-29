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
    fn uses_configured_client(&self) -> bool {
        self.claimant.is_none() && self.run_id.is_none()
    }

    /// Match the exact item, holder and epoch against a current claim projection.
    pub fn check_lease(&self, row: &Value) -> Result<(), String> {
        let holder = row["claimed_by"].as_str().unwrap_or_default();
        let epoch = row["epoch"].as_u64().unwrap_or_default();
        let reason = if row["key"] != self.key {
            "item missing or differs from the recorded grant"
        } else if holder.is_empty() || self.claimant.as_deref().unwrap_or(holder) != holder {
            "holder differs from the recorded claimant"
        } else if epoch == 0 || (self.epoch != 0 || self.run_id.is_some()) && epoch != self.epoch {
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
    let mut observed = Vec::with_capacity(grants.len());
    for grant in grants {
        let row = if grant.uses_configured_client() {
            configured(tools, &["show", "--json", &grant.key], deadline)?
        } else {
            live_claim(&grant.key, tools, Some(deadline))?
        };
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
    if let [_, _, ..] = grants {
        let snapshot = if grants.iter().any(LiveGrant::uses_configured_client) {
            configured(tools, &["snapshot", "--json"], deadline)?
        } else {
            let mut curl = Command::new("curl");
            curl.env("PATH", tools);
            claim_snapshot_with(curl, deadline)?
        };
        let rows = snapshot["items"]
            .as_array()
            .ok_or("Keeper claim snapshot missing items")?;
        for (grant, before) in grants.iter().zip(observed) {
            let mut matching = rows.iter().filter(|row| row["key"] == grant.key);
            let row = matching
                .next()
                .ok_or_else(|| format!("Keeper claim on {}: item missing", grant.key))?;
            grant.check_lease(row)?;
            // The binding is recorded for the acquisition epoch. Both endpoints
            // expose that epoch and holder, while only the snapshot has a revision.
            if matching.next().is_some()
                || row["claimed_by"] != before["claimed_by"]
                || row["epoch"] != before["epoch"]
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

fn configured(tools: &OsStr, args: &[&str], deadline: Instant) -> Result<Value, String> {
    let output = pg_worker_core::host_command::capture_with_environment_limit_until(
        Command::new("pg").args(args).env("PATH", tools),
        deadline,
        32 * 1024 * 1024,
    )
    .map_err(|err| format!("Keeper {}: {err}", args[0]))?;
    if !output.status.success()
        || String::from_utf8_lossy(&output.stderr).contains("READ-ONLY fallback")
    {
        return Err(format!("Keeper {} refused publication", args[0]));
    }
    serde_json::from_slice(&output.stdout).map_err(|err| err.to_string())
}

/// Carry an already checked roster to the managed hook for its final Keeper read.
pub fn attach_push_fence(
    command: &mut Command,
    repo: &std::path::Path,
    grants: &[LiveGrant],
) -> Result<(), String> {
    use pg_worker_core::writer_publish::{self, SCOPE_FENCE, SCOPE_FENCE_EXE};
    command.env_remove(SCOPE_FENCE).env_remove(SCOPE_FENCE_EXE);
    if !grants.is_empty() && writer_publish::is_managed_repository(repo) {
        writer_publish::verify_managed_hooks(repo)?;
        command
            .env(
                SCOPE_FENCE,
                serde_json::to_string(grants).map_err(|err| err.to_string())?,
            )
            .env(
                SCOPE_FENCE_EXE,
                std::env::current_exe().map_err(|err| err.to_string())?,
            );
    }
    Ok(())
}

/// Run the same live validation after the managed hook's existing checks.
pub fn confirm_push_fence() -> Result<(), String> {
    let encoded = std::env::var(pg_worker_core::writer_publish::SCOPE_FENCE)
        .map_err(|err| err.to_string())?;
    let grants: Vec<LiveGrant> = serde_json::from_str(&encoded).map_err(|err| err.to_string())?;
    confirm_grants(&grants, &std::env::var_os("PATH").unwrap_or_default())
}
