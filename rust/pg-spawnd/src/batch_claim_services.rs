//! Read and verify launcher claim receipts through the Keeper boundary.
use super::*;
use pg_spawnd::lane_keeper::{live_claim, LiveGrant};

/// Only a complete launch-owned roster participates in the new claim lifecycle.
pub(in super::super) fn launch_owned(admission: &Admission) -> bool {
    admission
        .launch_claimed
        .as_ref()
        .is_some_and(|keys| !keys.is_empty() && keys.len() == admission.epochs.len())
}
impl Services {
    /// Project an admitted batch grant into the shared live Keeper fence.
    pub(super) fn live_grant(&self, claimant: &str, grant: &Grant) -> LiveGrant {
        LiveGrant {
            key: grant.key.clone(),
            claimant: Some(claimant.into()),
            epoch: grant.epoch,
            run_id: grant.run_bound.then(|| self.run_id.clone()),
            allow_legacy: false,
        }
    }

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
        let row = live_claim(&grant.key, &self.tool_path, deadline)?;
        self.live_grant(claimant, grant).check(&row)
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
                if grant.key != *key {
                    return Err(format!("Keeper claim roster differs at {key}"));
                }
                let row = rows
                    .iter()
                    .find(|row| row["key"] == *key)
                    .ok_or_else(|| format!("Keeper claim on {key}: item missing"))?;
                self.live_grant(claimant, grant).check_lease(row)?;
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
    pub(super) fn read_admission(&self) -> Result<Option<Receipt<Admission>>, String> {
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

    /// Read the publication roster from the same admission and digest used by renewal.
    pub(in super::super) fn publication_grants(
        &self,
        items: &[String],
        claim: &Claim,
    ) -> Result<Vec<LiveGrant>, String> {
        Ok(self
            .checked_admission(items, claim)?
            .map_or_else(Vec::new, |(claimant, grants)| {
                grants
                    .iter()
                    .map(|grant| self.live_grant(&claimant, grant))
                    .collect()
            }))
    }

    /// Check receipt identity before exposing any of its saved epochs.
    pub(super) fn checked_admission(
        &self,
        items: &[String],
        claim: &Claim,
    ) -> Result<Option<(String, Vec<Grant>)>, String> {
        let Some(admission) = self.read_admission()? else {
            return Ok(None);
        };
        if admission.common.state != "admitted" {
            return Err("launcher claim has been released".into());
        }
        let grants = Self::admitted_grants(&admission, items)?;
        if claim.claim != Self::claim_digest(&grants)?.claim {
            return Err("saved epoch receipt differs from the batch claim".into());
        }
        Ok(Some((admission.detail.claimant, grants)))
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
