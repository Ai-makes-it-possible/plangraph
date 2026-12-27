//! Read and verify launcher claim receipts through the Keeper boundary.
use super::*;

#[derive(Debug)]
pub(in super::super) enum ClaimCheck {
    Ended(String),
    Unavailable(String),
}

impl ClaimCheck {
    pub(in super::super) fn reason(self) -> String {
        match self {
            Self::Ended(reason) | Self::Unavailable(reason) => reason,
        }
    }
}

/// A declared handoff must name an epoch for every item and no others.
pub(in super::super) fn handoff(
    card: &Value,
    items: &[String],
) -> Result<Option<Vec<Grant>>, String> {
    let Some(value) = card.get("claim_epochs") else {
        return Ok(None);
    };
    let epochs = pg_spawnd::lane_claim::presented(value).map_err(|error| error.message)?;
    if value
        .as_object()
        .is_some_and(|given| given.len() != epochs.len())
    {
        return Err(format!(
            "duplicate claim epochs in handoff for {}",
            items.join(", ")
        ));
    }
    let grants = items
        .iter()
        .map(|key| {
            let epoch = epochs
                .get(key)
                .ok_or_else(|| format!("claim epoch handoff is missing {key}"))?;
            Ok(Grant {
                key: key.clone(),
                epoch: *epoch,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    if let Some(key) = epochs.keys().find(|key| !items.contains(key)) {
        return Err(format!(
            "claim epoch handoff contains unassigned item {key}"
        ));
    }
    Ok(Some(grants))
}

pub(in super::super) fn requested_claimant<'a>(
    card: &'a Value,
    items: &[String],
) -> Result<Option<&'a str>, String> {
    card.get("claimant")
        .map(|name| {
            name.as_str()
                .filter(|name| !name.trim().is_empty() && !name.chars().any(char::is_control))
                .ok_or_else(|| {
                    format!(
                        "Keeper claim on {}: invalid claimant name",
                        items.join(", ")
                    )
                })
        })
        .transpose()
}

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
        claimant: &str,
        grants: &[Grant],
    ) -> Result<(), ClaimCheck> {
        grants.iter().try_for_each(|grant| {
            let key = &grant.key;
            let row = pg_spawnd::lane_keeper::live_claim(key, &self.tool_path)
                .map_err(ClaimCheck::Unavailable)?;
            if row["error"] == "not_found" {
                return Err(ClaimCheck::Ended(format!(
                    "Keeper claim on {key}: item missing"
                )));
            }
            if row["key"] != *key || !row["state"].is_string() {
                return Err(ClaimCheck::Unavailable(format!(
                    "Keeper did not return the live claim on {key}"
                )));
            }
            live_grant(Some(&row), key, claimant, grant)
                .map(|_| ())
                .map_err(ClaimCheck::Ended)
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
    let reason = match row {
        None => "item missing",
        Some(row) if row["state"] != "claimed" => "item is no longer claimed",
        Some(row) if row["claimed_by"] != claimant => "holder differs from the requested claimant",
        Some(row) if grant.key != key || row["epoch"] != grant.epoch => {
            "epoch differs from the handoff"
        }
        Some(row) if !current_lease(row) => "lease is missing or expired",
        Some(row) => return Ok(row),
    };
    Err(format!("Keeper claim on {key}: {reason}"))
}
