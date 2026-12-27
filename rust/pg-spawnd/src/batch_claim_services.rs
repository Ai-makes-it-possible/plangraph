//! Read and verify launcher claim receipts through the Keeper boundary.
use super::*;

impl Services {
    /// Confirm the process's configured login, without returning or storing its credential.
    pub(in super::super) fn principal(&self, deadline: Option<Instant>) -> Result<String, String> {
        let (code, who) = invoke_keeper(self.keeper("whoami"), 15, deadline, "Keeper claimant")?;
        who["name"]
            .as_str()
            .filter(|name| code == 0 && !name.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "Keeper claimant has no authenticated name".into())
    }

    /// Verify the live holder and epoch for every admitted item without renewing the lease.
    pub(in super::super) fn confirm(
        &self,
        items: &[String],
        claimant: &str,
        grants: &[Grant],
    ) -> Result<(), String> {
        if items.len() != grants.len() {
            return Err("claim roster length differs".into());
        }
        items.iter().zip(grants).try_for_each(|(key, grant)| {
            let mut show = self.keeper("show");
            show.arg(key);
            let (code, row) = invoke(show, 15, None, "show live claim")?;
            if code != 0 || row["key"] != *key {
                return Err(format!("Keeper did not return the live claim on {key}"));
            }
            live_grant(Some(&row), key, claimant, grant)?;
            Ok(())
        })
    }

    /// Read each item's revision and validate its grant in the same live Keeper snapshot.
    pub(in super::super) fn admission_revisions(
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
                live_grant(row, key, claimant, grant)?["updated_at"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("Keeper did not return a revision for {key}"))
            })
            .collect()
    }

    /// Resolve the chain admission for a launch-backed batch.
    pub(super) fn read_admission(&self) -> Result<Option<Receipt<Admission>>, String> {
        if self
            .claim_path
            .file_name()
            .is_none_or(|name| name != "admission.json")
        {
            return Ok(None);
        }
        let state = self
            .claim_path
            .ancestors()
            .nth(4)
            .ok_or("admission has no state root")?;
        chain_record::read(state, &self.run_id)
            .map_err(|error| error.to_string())?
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
            })
            .collect())
    }

    /// Match the durable transaction to the runner's existing claim checkpoint.
    pub(super) fn claim_digest(grants: &[Grant]) -> Result<Claim, String> {
        let encoded = serde_json::to_string(grants).map_err(|error| error.to_string())?;
        Ok(Claim {
            claim: key(&encoded),
        })
    }
}

/// Require the item identity, claimant and epoch to match a currently held lease.
fn live_grant<'a>(
    row: Option<&'a Value>,
    key: &str,
    claimant: &str,
    grant: &Grant,
) -> Result<&'a Value, String> {
    row.filter(|row| {
        key == grant.key
            && row["key"] == key
            && row["epoch"] == grant.epoch
            && row["claimed_by"] == claimant
            && row["state"] == "claimed"
            && current_lease(row)
    })
    .ok_or_else(|| format!("Keeper claim on {key} does not match the admitted claimant and epoch"))
}
