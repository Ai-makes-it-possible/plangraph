//! The batch's Keeper claim and lease operations.
use pg_worker_core::{
    batch_steps::Claim,
    run::{
        chain_record::{self, Admission, Receipt},
        record_io::atomic_write_private,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub(super) key: String,
    pub(super) epoch: u64,
}

#[derive(Debug)]
pub(super) struct ClaimAnswer {
    pub(super) grants: Vec<Grant>,
    pub(super) refusal: Option<ClaimRefusal>,
}

#[derive(Debug)]
pub(super) enum ClaimRefusal {
    Collision(String),
    Denied(String),
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum ClaimRecord {
    Held { grants: Vec<Grant> },
    Refused,
}

pub(super) struct Services {
    pub(super) repo: String,
    pub(super) base: String,
    pub(super) run_id: String,
    pub(super) repo_dir: PathBuf,
    pub(super) tool_path: String,
    pub(super) claim_path: PathBuf,
}

fn key(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn invoke(command: Command, timeout: u64, label: &str) -> Result<(i32, Value), String> {
    let (code, bytes, diagnostic) =
        crate::adapter::run_command(command, Duration::from_secs(timeout))
            .map_err(|error| format!("{label}: {}", error.into_error_data().message))?;
    decode_response(code, &bytes, &diagnostic, label)
}

/// Read a Keeper CLI reply with the operation cap and an optional launch deadline.
fn invoke_keeper(
    mut command: Command,
    timeout: u64,
    deadline: Option<Instant>,
    label: &str,
) -> Result<(i32, Value), String> {
    let Some(end) = deadline else {
        return invoke(command, timeout, label);
    };
    let end = end.min(Instant::now() + Duration::from_secs(timeout));
    command.stdin(std::process::Stdio::null());
    let output = pg_worker_core::host_command::capture_with_environment_limit_until(
        &mut command,
        end,
        4 * 1024 * 1024,
    )
    .map_err(|error| format!("{label}: {error}"))?;
    decode_response(
        output.status.code().unwrap_or(-1),
        &output.stdout,
        &pg_worker_core::redact::redact(String::from_utf8_lossy(&output.stderr).trim()),
        label,
    )
}

/// Decode the Keeper response without dropping the refusal diagnostic.
fn decode_response(
    code: i32,
    bytes: &[u8],
    diagnostic: &str,
    label: &str,
) -> Result<(i32, Value), String> {
    if bytes.len() >= 4 * 1024 * 1024 {
        return Err(format!("{label}: response exceeds the record limit"));
    }
    let value = serde_json::from_slice(bytes)
        .map_err(|_| format!("{label}: invalid JSON response (exit {code}): {diagnostic}"))?;
    Ok((code, value))
}

fn ordered_rows<'a>(answer: &'a Value, items: &[String]) -> Result<&'a [Value], String> {
    let rows = answer["results"]
        .as_array()
        .ok_or("Keeper response missing results")?;
    if rows.len() != items.len()
        || rows
            .iter()
            .zip(items)
            .any(|(row, item)| row["key"] != *item)
    {
        return Err("Keeper response does not match the ordered items".into());
    }
    Ok(rows)
}

fn current_lease(row: &Value) -> bool {
    row["lease_until"]
        .as_str()
        .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
        .is_some_and(|until| until > chrono::Utc::now())
}

impl Services {
    pub(super) fn new_claim_request() -> String {
        key(&pg_worker_core::run::record::new_run_id())
    }

    fn keeper(&self, verb: &str) -> Command {
        let mut command = Command::new("pg");
        command
            .current_dir(&self.repo_dir)
            .env("PATH", &self.tool_path)
            .args([verb, "--json"])
            .env_remove("PG_IDEMPOTENCY_KEY")
            .env_remove("PG_EPOCH");
        command
    }

    fn read_claim(&self) -> Result<Option<ClaimRecord>, String> {
        use pg_spawnd::record_file::{read_json, ReadError};
        match read_json(&self.claim_path) {
            Ok(value) => serde_json::from_value(value)
                .map(Some)
                .map_err(|error| error.to_string()),
            Err(ReadError::Missing) => Ok(None),
            Err(ReadError::Invalid) => Err("invalid saved batch claim".into()),
        }
    }

    /// Validate the launcher receipt or use the standalone runner's existing claim checkpoint.
    pub(super) fn claim(&self, items: &[String]) -> Result<Claim, String> {
        self.claim_until(items, None)
    }

    /// Check standalone ownership within the supplied deadline before changing the saved grant.
    fn claim_until(&self, items: &[String], deadline: Option<Instant>) -> Result<Claim, String> {
        if let Some(admission) = self.read_admission()? {
            if admission.common.state != "admitted" {
                return Err("launcher claim has been released".into());
            }
            let grants = Self::admitted_grants(&admission, items)?;
            self.confirm(&admission.detail.claimant, &grants)?;
            return Self::claim_digest(&grants);
        }
        let saved = self.read_claim()?;
        let needs_checkpoint = saved.is_none();
        let grants = match saved {
            Some(ClaimRecord::Held { grants }) => grants,
            Some(ClaimRecord::Refused) => return Err("batch claim previously refused".into()),
            None => self.claim_standalone(items)?,
        };
        // An incomplete or unreachable heartbeat leaves ownership unknown. Keep the saved
        // grant (or the original request key) so the next attempt asks about the same epochs.
        let live = self.renewed_grants(items, &grants, deadline)?;
        let verified = if live.len() != grants.len() {
            Err("Keeper did not renew every saved epoch".into())
        } else if needs_checkpoint {
            self.save_claim(&ClaimRecord::Held {
                grants: grants.clone(),
            })
            .map_err(|error| format!("cannot save batch claim: {error}"))
        } else {
            Ok(())
        };
        if let Err(reason) = verified {
            return Err(match self.release_claims(&grants, None) {
                Ok(()) => reason,
                Err(cleanup) => format!("{reason}; batch claim rollback failed: {cleanup}"),
            });
        }
        Self::claim_digest(&grants)
    }

    /// Preserve the standalone request key and settle any grants from a refused request.
    fn claim_standalone(&self, items: &[String]) -> Result<Vec<Grant>, String> {
        let request = key(&format!("{}:claim:1", self.run_id));
        let answer = self.request_claim(items, &request, None)?;
        if answer.refusal.is_some() {
            self.release_claims(&answer.grants, None)?;
            self.save_claim(&ClaimRecord::Refused)?;
            return Err("claim-batch refused at least one item or granted another base".into());
        }
        Ok(answer.grants)
    }

    /// Return every acknowledged grant even when one release fails.
    pub(super) fn release_claims(
        &self,
        grants: &[Grant],
        deadline: Option<Instant>,
    ) -> Result<(), String> {
        let failures: Vec<_> = grants
            .iter()
            .filter_map(|grant| {
                self.release(grant, deadline)
                    .err()
                    .map(|error| format!("{}: {error}", grant.key))
            })
            .collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join(", "))
        }
    }

    /// Preserve the standalone runner's saved claim format.
    fn save_claim(&self, claim: &ClaimRecord) -> Result<(), String> {
        let bytes = serde_json::to_vec(claim).map_err(|error| error.to_string())?;
        atomic_write_private(&self.claim_path, &bytes).map_err(|error| error.to_string())
    }

    /// Return all acknowledged epochs, even when Keeper refused part of the batch.
    pub(super) fn request_claim(
        &self,
        items: &[String],
        request: &str,
        deadline: Option<Instant>,
    ) -> Result<ClaimAnswer, String> {
        let mut command = self.keeper("claim-batch");
        command.args(items).env("PG_IDEMPOTENCY_KEY", request);
        let timeout = if deadline.is_some() { 45 } else { 120 };
        let (code, answer) = invoke_keeper(command, timeout, deadline, "claim-batch")
            .map_err(|reason| format!("{reason}; claim outcome unknown, retaining request key"))?;
        if !matches!(code, 0 | 2) {
            return Err(format!("claim-batch: outcome unknown (exit {code})"));
        }
        let rows = ordered_rows(&answer, items)?;
        let mut grants = Vec::new();
        let mut refused = code != 0;
        for (row, item) in rows.iter().zip(items) {
            match (row["epoch"].as_u64(), row["error"].as_str()) {
                (Some(epoch), None) if epoch > 0 => {
                    if !current_lease(row)
                        || row["base_sha"].as_str().is_some_and(|sha| sha != self.base)
                    {
                        refused = true;
                    }
                    grants.push(Grant {
                        key: item.clone(),
                        epoch,
                    });
                }
                (None, Some(_)) => refused = true,
                _ => return Err("claim-batch: malformed reply, retain the same request key".into()),
            }
        }
        let refusal = refused.then(|| {
            if let Some(item) = rows
                .iter()
                .find(|row| pg_spawnd::lane_claim::is_claim_collision(row))
            {
                ClaimRefusal::Collision(item["key"].as_str().expect("checked item key").into())
            } else {
                let reason = rows
                    .iter()
                    .find_map(|row| row["msg"].as_str().or(row["error"].as_str()));
                ClaimRefusal::Denied(
                    reason
                        .unwrap_or("granted another base or an expired lease")
                        .into(),
                )
            }
        });
        Ok(ClaimAnswer { grants, refusal })
    }

    pub(super) fn claim_refusal(&self, refusal: ClaimRefusal, deadline: Instant) -> String {
        match refusal {
            ClaimRefusal::Collision(item) => self.claim_collision(&item, deadline),
            ClaimRefusal::Denied(reason) => format!("claim-batch refused: {reason}"),
        }
    }

    /// Read the holder when another launcher won between the lane check and the claim.
    fn claim_collision(&self, item: &str, deadline: Instant) -> String {
        let mut show = self.keeper("show");
        show.arg(item);
        let holder = match invoke_keeper(show, 15, Some(deadline), "show live claim") {
            Ok((0, row)) if row["key"] == item && row["state"] == "claimed" => row,
            _ => Value::Null,
        };
        format!(
            "lane_collision: {item} is held by {}",
            pg_spawnd::lane_claim::launch_holder(&holder)
        )
    }

    /// Return one fenced epoch and confirm a release that did not report success.
    pub(super) fn release(&self, grant: &Grant, deadline: Option<Instant>) -> Result<(), String> {
        let mut command = self.keeper("release");
        command
            .arg(&grant.key)
            .env("PG_EPOCH", grant.epoch.to_string());
        if invoke_keeper(command, 120, deadline, "release").is_ok_and(|(code, _)| code == 0) {
            return Ok(());
        }
        if self.claim_gone(grant, deadline)? {
            Ok(())
        } else {
            Err("claim release could not be confirmed".into())
        }
    }

    fn claim_gone(&self, grant: &Grant, deadline: Option<Instant>) -> Result<bool, String> {
        let mut show = self.keeper("show");
        show.arg(&grant.key);
        let (code, item) = invoke_keeper(show, 120, deadline, "show live claim")?;
        Ok(code == 0
            && item["key"] == grant.key
            && item["epoch"].as_u64().is_some_and(|epoch| {
                epoch != grant.epoch
                    || item["state"]
                        .as_str()
                        .is_some_and(|state| state != "claimed")
            }))
    }

    /// Check an admitted lease or renew the epochs of a standalone batch claim.
    pub(super) fn renew(&self, items: &[String], claim: &Claim) -> Result<(), String> {
        if let Some(admission) = self.read_admission()? {
            if admission.common.state != "admitted" {
                return Err("launcher claim has been released".into());
            }
            let grants = Self::admitted_grants(&admission, items)?;
            if claim.claim != Self::claim_digest(&grants)?.claim {
                return Err("saved epoch receipt differs from the batch claim".into());
            }
            return self.confirm(&admission.detail.claimant, &grants);
        }
        let grants = self.standalone_grants(items, claim)?;
        self.verify(items, &grants)
    }

    /// Bind the persisted runner claim to the standalone epoch file.
    pub(super) fn standalone_grants(
        &self,
        items: &[String],
        claim: &Claim,
    ) -> Result<Vec<Grant>, String> {
        let grants = self
            .saved_standalone_grants(items)?
            .ok_or("saved batch claim unavailable")?;
        if claim.claim != Self::claim_digest(&grants)?.claim {
            return Err("saved epoch receipt differs from the batch claim".into());
        }
        Ok(grants)
    }

    /// Read saved epochs even when the runner stopped before writing the claim row.
    pub(super) fn saved_standalone_grants(
        &self,
        items: &[String],
    ) -> Result<Option<Vec<Grant>>, String> {
        let Some(ClaimRecord::Held { grants }) = self.read_claim()? else {
            return Ok(None);
        };
        Self::validate_grants(items, &grants)?;
        Ok(Some(grants))
    }

    /// Require one positive saved epoch per admitted item, in roster order.
    fn validate_grants(items: &[String], grants: &[Grant]) -> Result<(), String> {
        if grants.len() != items.len()
            || grants
                .iter()
                .zip(items)
                .any(|(grant, item)| grant.key != *item || grant.epoch == 0)
        {
            return Err("saved claims do not match the ordered batch items".into());
        }
        Ok(())
    }

    pub(super) fn verify(&self, items: &[String], grants: &[Grant]) -> Result<(), String> {
        if self.renewed_grants(items, grants, None)?.len() == grants.len() {
            Ok(())
        } else {
            Err("Keeper did not renew every saved epoch".into())
        }
    }

    /// Return the live members of a batch. Only a definitive Keeper reply ends an epoch.
    pub(super) fn renewed_grants<'a>(
        &self,
        items: &[String],
        grants: &'a [Grant],
        deadline: Option<Instant>,
    ) -> Result<Vec<&'a Grant>, String> {
        Self::validate_grants(items, grants)?;
        let mut command = self.keeper("heartbeat-batch");
        for grant in grants {
            command.args(["--claim", &grant.key, &grant.epoch.to_string()]);
        }
        let (code, answer) = invoke_keeper(command, 120, deadline, "heartbeat-batch")?;
        if !matches!(code, 0 | 2) {
            return Err("Keeper did not renew every saved epoch".into());
        }
        let mut live = Vec::new();
        for (row, grant) in ordered_rows(&answer, items)?.iter().zip(grants) {
            match row["error"].as_str() {
                None if row["epoch"] == grant.epoch && current_lease(row) => live.push(grant),
                Some("bad_state" | "epoch_stale" | "not_found" | "locked") if code == 2 => {}
                Some("forbidden") if code == 2 && self.claim_gone(grant, None)? => {}
                _ => {
                    return Err(format!(
                        "Keeper did not renew saved epoch for {}",
                        grant.key
                    ))
                }
            }
        }
        if code == 2 && live.len() == grants.len() {
            return Err("Keeper did not renew every saved epoch".into());
        }
        Ok(live)
    }
}

#[cfg(test)]
#[path = "native_batch_services_tests.rs"]
mod tests;

#[path = "batch_claim_services.rs"]
mod launch_receipt;
pub(super) use launch_receipt::launch_owned;
