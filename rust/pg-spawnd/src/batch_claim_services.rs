//! Read and verify launcher claim receipts through the Keeper boundary.
use super::*;

impl Services {
    /// Confirm the process's configured login, without returning or storing its credential.
    pub(in super::super) fn principal(&self) -> Result<String, String> {
        let (code, who) = invoke(self.keeper("whoami"), 15, None, "Keeper claimant")?;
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
    ) -> Result<Vec<String>, String> {
        if items.len() != grants.len() {
            return Err("claim roster length differs".into());
        }
        items
            .iter()
            .zip(grants)
            .map(|(key, grant)| {
                let mut show = self.keeper("show");
                show.arg(key);
                let (code, row) = invoke(show, 15, None, "show live claim")?;
                if code != 0
                    || key != &grant.key
                    || row["key"] != *key
                    || row["epoch"] != grant.epoch
                    || row["claimed_by"] != claimant
                    || row["state"] != "claimed"
                    || !current_lease(&row)
                {
                    return Err(format!(
                        "Keeper claim on {key} does not match the admitted claimant and epoch"
                    ));
                }
                row["revision"]
                    .as_str()
                    .or_else(|| row["updated_at"].as_str())
                    .filter(|text| !text.is_empty())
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
