//! Read and verify launcher claim receipts through the Keeper boundary.
use super::*;
use pg_spawnd::lane_keeper::{confirm_live_grant, live_grant};

/// Only a complete launch-owned roster participates in the new claim lifecycle.
pub(in super::super) fn launch_owned(admission: &Admission) -> bool {
    admission
        .launch_claimed
        .as_ref()
        .is_some_and(|keys| !keys.is_empty() && keys.len() == admission.epochs.len())
}

impl Services {
    /// Confirm the process's configured login, without returning or storing its credential.
    pub(in super::super) fn principal(&self, deadline: Option<Instant>) -> Result<String, String> {
        self.keeper_identity(deadline).map(|(name, _)| name)
    }

    /// Read the authenticated claimant and whether its role requires run-bound writes.
    pub(in super::super) fn keeper_identity(
        &self,
        deadline: Option<Instant>,
    ) -> Result<(String, bool), String> {
        let (code, who) = invoke_keeper(self.keeper("whoami"), 15, deadline, "Keeper claimant")?;
        who["name"]
            .as_str()
            .filter(|name| code == 0 && !name.is_empty())
            .map(|name| (name.to_owned(), who["role"] == "spawner"))
            .ok_or_else(|| "Keeper claimant has no authenticated name".into())
    }

    /// Verify the live grants of an admitted batch without renewing its leases.
    pub(in super::super) fn confirm(&self, claimant: &str, grants: &[Grant]) -> Result<(), String> {
        grants
            .iter()
            .try_for_each(|grant| self.confirm_grant(claimant, grant, None))
    }

    /// Confirm the holder, epoch, lease and any required run binding in the live item response.
    fn confirm_grant(
        &self,
        claimant: &str,
        grant: &Grant,
        deadline: Option<Instant>,
    ) -> Result<(), String> {
        confirm_live_grant(
            &grant.key,
            Some(claimant),
            grant.epoch,
            grant.run_bound.then_some(self.run_id.as_str()),
            &self.tool_path,
            deadline,
        )
    }

    /// Read the revisions from a live snapshot and confirm bound runs through the item endpoint.
    pub(in super::super) fn admission_revisions(
        &self,
        items: &[String],
        claimant: &str,
        grants: &[Grant],
        deadline: Instant,
    ) -> Result<Vec<String>, String> {
        if items.len() != grants.len() {
            return Err("claim roster length differs".into());
        }
        let snapshot = pg_spawnd::lane_keeper::claim_snapshot(deadline)?;
        let rows = snapshot["items"]
            .as_array()
            .ok_or("Keeper snapshot missing items")?;
        items
            .iter()
            .zip(grants)
            .map(|(key, grant)| {
                let row = rows.iter().find(|row| row["key"] == *key);
                if grant.key != *key {
                    return Err(format!("Keeper claim roster differs at {key}"));
                }
                let row = live_grant(row, key, Some(claimant), grant.epoch)?;
                if grant.run_bound {
                    self.confirm_grant(claimant, grant, Some(deadline))?;
                }
                row["updated_at"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("Keeper did not return a revision for {key}"))
            })
            .collect()
    }

    /// Select the claim checkpoint bound by the launcher or the standalone runner.
    pub(in super::super) fn uses_launcher_admission(&self) -> bool {
        self.claim_path
            .file_name()
            .is_some_and(|name| name == "admission.json")
    }

    /// Resolve the chain admission for a launch-backed batch.
    pub(in super::super) fn read_admission(&self) -> Result<Option<Receipt<Admission>>, String> {
        if !self.uses_launcher_admission() {
            return Ok(None);
        }
        let state = self
            .claim_path
            .ancestors()
            .nth(4)
            .ok_or("admission has no state root")?;
        chain_record::read(state, &self.run_id)
            .map_err(|error| error.to_string())?
            .filter(|admission: &Receipt<Admission>| launch_owned(&admission.detail))
            .map(Some)
            .ok_or_else(|| "launcher admission missing".into())
    }

    /// Reorder saved epochs to the exact roster expected by Keeper's batch replies.
    pub(in super::super) fn admitted_grants(
        admission: &Receipt<Admission>,
        items: &[String],
    ) -> Result<Vec<Grant>, String> {
        if !admission
            .common
            .items
            .iter()
            .map(|item| &item.key)
            .eq(items)
        {
            return Err("launcher admission differs from the ordered batch items".into());
        }
        Ok(items
            .iter()
            .map(|key| Grant {
                key: key.clone(),
                epoch: admission.detail.epochs[key],
                run_bound: admission.detail.run_bound,
            })
            .collect())
    }

    /// Match the durable transaction to the runner's existing claim checkpoint.
    pub(super) fn claim_digest(grants: &[Grant]) -> Result<Claim, String> {
        let epochs: Vec<_> = grants
            .iter()
            .map(|grant| Grant {
                run_bound: false,
                ..grant.clone()
            })
            .collect();
        let encoded = serde_json::to_string(&epochs).map_err(|error| error.to_string())?;
        Ok(Claim {
            claim: key(&encoded),
        })
    }
}
