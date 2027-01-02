//! The batch's existing Keeper CLI and exact-tuple executable provider boundaries.
use pg_worker_core::{
    batch_steps::{CiClass, Claim, Classification, TrainJoin},
    run::{
        chain_record::{self, Admission, Receipt},
        record_io::atomic_write_private,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const RUN_BOUND_REQUEST: &str = "v2-";
const SPAWNER_ROLE_REFUSAL: &str = "forbidden: role 'spawner' may not do this";
const MISSING_SPAWNER_RUN: &str = "forbidden: spawner lease requests require a valid run_id";
const SPAWNER_RESUME_NEEDS_ADMISSION: &str =
    "batch resume needs a saved spawner admission. Use a fresh start through the spawner (D-7858).";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub(super) key: String,
    pub(super) epoch: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) run_bound: bool,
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

#[derive(PartialEq, Eq)]
enum ClaimAfterRefusal {
    Ended,
    InReview,
    Unconfirmed,
}

enum Renewal {
    Renewed,
    Ended,
    InReview,
}

pub(super) struct Services {
    pub(super) repo: String,
    pub(super) batch: String,
    pub(super) base: String,
    pub(super) run_id: String,
    pub(super) repo_dir: PathBuf,
    pub(super) tool_path: String,
    pub(super) claim_path: PathBuf,
    pub(super) ci: PathBuf,
    pub(super) train: PathBuf,
}

fn key(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn provider_command(program: &Path, directory: &Path, tools: &str) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(directory)
        .env("PATH", tools)
        .env_remove("GH_REPO");
    command
}

fn invoke(
    command: Command,
    timeout: u64,
    input: Option<&Value>,
    label: &str,
) -> Result<(i32, Value), String> {
    let input = input.map(Value::to_string);
    let (code, bytes, diagnostic) =
        crate::adapter::run_command_input(command, Duration::from_secs(timeout), input.as_deref())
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
        return invoke(command, timeout, None, label);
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

/// Decode the Keeper or provider response without dropping the refusal diagnostic.
fn decode_response(
    code: i32,
    bytes: &[u8],
    diagnostic: &str,
    label: &str,
) -> Result<(i32, Value), String> {
    if bytes.len() >= 4 * 1024 * 1024 {
        return Err(format!("{label}: response exceeds the record limit"));
    }
    if label == "claim-batch" && code == 2 && bytes.is_empty() {
        match diagnostic {
            SPAWNER_ROLE_REFUSAL | MISSING_SPAWNER_RUN => {
                return Ok((code, json!({"error":"forbidden","msg":diagnostic})));
            }
            _ => {}
        }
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

fn exact_fields(response: &Value, request: &Value, label: &str) -> Result<(), String> {
    for (field, value) in request.as_object().expect("typed request") {
        if response.get(field) != Some(value) {
            return Err(format!("{label}: response does not match {field}"));
        }
    }
    Ok(())
}

impl Services {
    /// Give new claims a request key that identifies the body format for replay.
    pub(super) fn new_claim_request(run_bound: bool) -> String {
        let request = key(&pg_worker_core::run::record::new_run_id());
        if run_bound {
            format!("{RUN_BOUND_REQUEST}{request}")
        } else {
            request
        }
    }

    fn command(&self, path: &Path) -> Command {
        provider_command(path, &self.repo_dir, &self.tool_path)
    }

    /// Keep the configured login and select the native client for run-bound writes.
    fn keeper_command(&self, verb: &str, run_bound: bool) -> Command {
        let mut command = if run_bound {
            let mut command = pg_spawnd::lane_keeper::lease_cli(&self.run_id);
            command
                .current_dir(&self.repo_dir)
                .env("PATH", &self.tool_path)
                .env_remove("GH_REPO");
            command
        } else {
            let mut command = self.command(Path::new("pg"));
            command.env_remove("PG_CLAIM_RUN_ID");
            command
        };
        command
            .args([verb, "--json"])
            .env_remove("PG_IDEMPOTENCY_KEY")
            .env_remove("PG_EPOCH");
        command
    }

    /// Use the existing Keeper CLI for reads and identity checks.
    fn keeper(&self, verb: &str) -> Command {
        self.keeper_command(verb, false)
    }

    /// Read an ordinary standalone checkpoint without reviving an unwatched spawner lease.
    fn read_claim(&self) -> Result<Option<ClaimRecord>, String> {
        use pg_spawnd::record_file::{read_json, ReadError};
        match read_json(&self.claim_path) {
            Ok(value) => {
                let claim = serde_json::from_value(value).map_err(|error| error.to_string())?;
                if matches!(&claim, ClaimRecord::Held { grants } if grants.iter().any(|grant| grant.run_bound))
                {
                    return Err(SPAWNER_RESUME_NEEDS_ADMISSION.into());
                }
                Ok(Some(claim))
            }
            Err(ReadError::Missing) => Ok(None),
            Err(ReadError::Invalid) => Err("invalid saved batch claim".into()),
        }
    }

    /// Validate the launcher receipt or use the standalone runner's existing claim checkpoint.
    pub(super) fn claim(&self, items: &[String]) -> Result<Claim, String> {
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
        // Keeper can replay the original grant response after those epochs were returned.
        self.verify(items, &grants)?;
        if needs_checkpoint {
            self.save_claim(&ClaimRecord::Held {
                grants: grants.clone(),
            })
            .map_err(|error| {
                let reason = format!("cannot save batch claim: {error}");
                match self.release_claims(&grants, None) {
                    Ok(()) => reason,
                    Err(cleanup) => format!("{reason}; batch claim rollback failed: {cleanup}"),
                }
            })?;
        }
        Self::claim_digest(&grants)
    }

    /// Acquire a standalone claim through the ordinary login's existing request key.
    fn claim_standalone(&self, items: &[String]) -> Result<Vec<Grant>, String> {
        let (_, run_bound) = self.keeper_identity(None)?;
        if run_bound {
            return Err(SPAWNER_RESUME_NEEDS_ADMISSION.into());
        }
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
    pub(super) fn release_claims<'a>(
        &self,
        grants: impl IntoIterator<Item = &'a Grant>,
        deadline: Option<Instant>,
    ) -> Result<(), String> {
        let failures: Vec<_> = grants
            .into_iter()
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
        // Keeper fingerprints the full body. Replay a pending pre-upgrade request as saved.
        let run_bound = request.starts_with(RUN_BOUND_REQUEST);
        let mut command = self.keeper_command("claim-batch", run_bound);
        command.args(items).env("PG_IDEMPOTENCY_KEY", request);
        let timeout = if deadline.is_some() { 45 } else { 120 };
        let (code, answer) = invoke_keeper(command, timeout, deadline, "claim-batch")
            .map_err(|reason| format!("{reason}; claim outcome unknown, retaining request key"))?;
        if !matches!(code, 0 | 2) {
            return Err(format!("claim-batch: outcome unknown (exit {code})"));
        }
        if code == 2 && answer["error"] == "forbidden" {
            return Ok(ClaimAnswer {
                grants: Vec::new(),
                refusal: Some(ClaimRefusal::Denied(
                    answer["msg"].as_str().unwrap_or("forbidden").to_owned(),
                )),
            });
        }
        let rows = ordered_rows(&answer, items)?;
        let mut grants = Vec::new();
        let mut refused = code != 0;
        let mut wrong_run = false;
        for (row, item) in rows.iter().zip(items) {
            match (row["epoch"].as_u64(), row["error"].as_str()) {
                (Some(epoch), None) if epoch > 0 => {
                    let matches_run = row["run_id"] == self.run_id;
                    wrong_run |= run_bound && !matches_run;
                    if !current_lease(row)
                        || row["base_sha"].as_str().is_some_and(|sha| sha != self.base)
                    {
                        refused = true;
                    }
                    grants.push(Grant {
                        key: item.clone(),
                        epoch,
                        // Rollback uses the run that made the request, even if the reply
                        // omitted or misreported it.
                        run_bound: run_bound || matches_run,
                    });
                }
                (None, Some(_)) => refused = true,
                _ => return Err("claim-batch: malformed reply, retain the same request key".into()),
            }
        }
        if wrong_run {
            return Ok(ClaimAnswer {
                grants,
                refusal: Some(ClaimRefusal::Denied(
                    "Keeper claim grant did not confirm the requested run_id".into(),
                )),
            });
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

    /// Append an incident to an item of the batch.
    pub(super) fn incident(&self, item: &str, text: &str) -> Result<(), String> {
        let mut command = self.keeper("incident");
        command.arg(item).args(["--text", text]);
        match invoke_keeper(command, 60, None, "incident") {
            Ok((0, _)) => Ok(()),
            _ => Err(format!("incident on {item} not filed")),
        }
    }

    /// Return one fenced epoch and confirm a release that did not report success.
    pub(super) fn release(&self, grant: &Grant, deadline: Option<Instant>) -> Result<(), String> {
        let mut command = self.keeper_command("release", grant.run_bound);
        command
            .arg(&grant.key)
            .env("PG_EPOCH", grant.epoch.to_string());
        if invoke_keeper(command, 120, deadline, "release")
            .is_ok_and(|(code, row)| code == 0 && row["key"] == grant.key)
        {
            return Ok(());
        }
        if self.claim_after_refusal(grant, deadline, None)? == ClaimAfterRefusal::Ended {
            Ok(())
        } else {
            Err("claim release could not be confirmed".into())
        }
    }

    /// Read current Keeper evidence after a refusal. A run can resume at the same epoch after review.
    fn claim_after_refusal(
        &self,
        grant: &Grant,
        deadline: Option<Instant>,
        claimant: Option<&str>,
    ) -> Result<ClaimAfterRefusal, String> {
        let item = pg_spawnd::lane_keeper::live_claim(&grant.key, &self.tool_path, deadline)?;
        let epoch = item["epoch"]
            .as_u64()
            .filter(|&epoch| item["key"] == grant.key && epoch >= grant.epoch)
            .ok_or_else(|| format!("Keeper did not confirm the current epoch for {}", grant.key))?;
        let state = item["state"].as_str().unwrap_or_default();
        if epoch > grant.epoch
            || matches!(state, "open" | "done" | "cancelled")
            || (state == "parked"
                && item.get("claimed_by") == Some(&Value::Null)
                && item.get("lease_until") == Some(&Value::Null))
            || (!grant.run_bound && state == "in_review")
        {
            return Ok(ClaimAfterRefusal::Ended);
        }
        if matches!(state, "claimed" | "in_review") {
            let holder = item["claimed_by"].as_str().filter(|name| !name.is_empty());
            if claimant
                .zip(holder)
                .is_some_and(|(saved, current)| saved != current)
            {
                return Ok(ClaimAfterRefusal::Ended);
            }
            if grant.run_bound {
                let run = item["claim_run_id"]
                    .as_str()
                    .filter(|run| pg_worker_core::run::record::valid_run_id(run));
                match run {
                    Some(run) if run != self.run_id => return Ok(ClaimAfterRefusal::Ended),
                    Some(_)
                        if state == "in_review"
                            && claimant.is_none_or(|name| holder == Some(name)) =>
                    {
                        return Ok(ClaimAfterRefusal::InReview);
                    }
                    _ => {}
                }
            }
        }
        Ok(ClaimAfterRefusal::Unconfirmed)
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
        let Some(ClaimRecord::Held { grants }) = self.read_claim()? else {
            return Err("saved batch claim unavailable".into());
        };
        if claim.claim != Self::claim_digest(&grants)?.claim {
            return Err("saved epoch receipt differs from the batch claim".into());
        }
        self.verify(items, &grants)
    }

    /// Require every recorded grant for a batch step to proceed.
    pub(super) fn verify(&self, items: &[String], grants: &[Grant]) -> Result<(), String> {
        if self.renewed_grants(items, grants)?.len() == grants.len() {
            Ok(())
        } else {
            Err("Keeper did not renew every saved epoch".into())
        }
    }

    /// Return the live members, including a bound grant still in review.
    fn renewed_grants<'a>(
        &self,
        items: &[String],
        grants: &'a [Grant],
    ) -> Result<Vec<&'a Grant>, String> {
        self.heartbeat_grants(items, grants, None)?
            .into_iter()
            .zip(grants)
            .filter_map(|(result, grant)| match result {
                Ok(Renewal::Ended) => None,
                other => Some(other.map(|_| grant)),
            })
            .collect()
    }

    /// After a confirmed loss, return verified grants and resolve the whole original roster.
    pub(super) fn reconcile_launch_grants(
        &self,
        items: &[String],
        grants: &[Grant],
        claimant: &str,
    ) -> Result<bool, String> {
        let mut renewed = Vec::new();
        let mut failures = Vec::new();
        let mut ended = false;
        let mut in_review = false;
        for (status, grant) in self
            .heartbeat_grants(items, grants, Some(claimant))?
            .into_iter()
            .zip(grants)
        {
            match status {
                Ok(Renewal::Renewed) => renewed.push(grant),
                Ok(Renewal::Ended) => ended = true,
                Ok(Renewal::InReview) => in_review = true,
                Err(error) => failures.push(error),
            }
        }
        if ended {
            failures.extend(self.release_claims(renewed, None).err());
        }
        if failures.is_empty() {
            Ok(ended && !in_review)
        } else {
            Err(failures.join(", "))
        }
    }

    /// Validate the ordered response before classifying each original grant.
    fn heartbeat_grants(
        &self,
        items: &[String],
        grants: &[Grant],
        claimant: Option<&str>,
    ) -> Result<Vec<Result<Renewal, String>>, String> {
        if grants.len() != items.len()
            || grants
                .iter()
                .zip(items)
                .any(|(grant, item)| grant.key != *item || grant.epoch == 0)
        {
            return Err("saved claims do not match the ordered batch items".into());
        }
        // A Keeper claim batch runs under one login, so it has one lease transport.
        let run_bound = grants.first().is_some_and(|grant| grant.run_bound);
        if grants.iter().any(|grant| grant.run_bound != run_bound) {
            return Err("saved claims do not use the same lease transport".into());
        }
        let mut command = self.keeper_command("heartbeat-batch", run_bound);
        for grant in grants {
            command.args(["--claim", &grant.key, &grant.epoch.to_string()]);
        }
        let (code, answer) = invoke(command, 120, None, "heartbeat-batch")?;
        if !matches!(code, 0 | 2) {
            return Err("Keeper did not renew every saved epoch".into());
        }
        let outcomes: Vec<_> = ordered_rows(&answer, items)?
            .iter()
            .zip(grants)
            .map(|(row, grant)| self.heartbeat_grant(row, code == 2, grant, claimant))
            .collect();
        if code == 2
            && outcomes
                .iter()
                .all(|status| matches!(status, Ok(Renewal::Renewed)))
        {
            return Err("Keeper did not renew every saved epoch".into());
        }
        Ok(outcomes)
    }

    /// Accept a renewed epoch or resolve a Keeper refusal using the saved transport's evidence.
    fn heartbeat_grant(
        &self,
        row: &Value,
        partial: bool,
        grant: &Grant,
        claimant: Option<&str>,
    ) -> Result<Renewal, String> {
        let unconfirmed = || format!("Keeper did not renew saved epoch for {}", grant.key);
        match (partial, row["error"].as_str()) {
            (_, None)
                if row["epoch"] == grant.epoch
                    && (!grant.run_bound || row["run_id"] == self.run_id)
                    && current_lease(row) =>
            {
                Ok(Renewal::Renewed)
            }
            (true, Some("not_found")) => Ok(Renewal::Ended),
            (true, Some("bad_state" | "epoch_stale" | "locked")) if !grant.run_bound => {
                Ok(Renewal::Ended)
            }
            (true, Some("bad_state" | "epoch_stale" | "locked" | "forbidden")) => {
                match self.claim_after_refusal(grant, None, claimant)? {
                    ClaimAfterRefusal::Ended => Ok(Renewal::Ended),
                    ClaimAfterRefusal::InReview => Ok(Renewal::InReview),
                    ClaimAfterRefusal::Unconfirmed => Err(unconfirmed()),
                }
            }
            _ => Err(unconfirmed()),
        }
    }

    pub(super) fn ci_class(&self, head: &str, pr: u64) -> Result<CiClass, String> {
        let request = json!({"repo":self.repo,"head":head,"pr":pr});
        let (code, response) = invoke(
            self.command(&self.ci),
            1800,
            Some(&request),
            "CI classifier",
        )?;
        if code != 0 {
            return Err(format!("CI classifier refused (exit {code})"));
        }
        exact_fields(&response, &request, "CI classifier")?;
        let result: CiClass = serde_json::from_value(json!({
            "classification": response["classification"], "run": response["run"], "attempt": response["attempt"],
        })).map_err(|_| "CI classifier did not return completed classification evidence")?;
        if result.run == 0 || result.attempt == 0 {
            return Err("CI classifier returned a zero run or attempt".into());
        }
        Ok(result)
    }

    pub(super) fn train_join(
        &self,
        head: &str,
        pr: u64,
        ci: &CiClass,
    ) -> Result<TrainJoin, String> {
        if !matches!(ci.classification, Classification::Green) {
            return Err("train join requires the recorded green CI attempt".into());
        }
        let request = json!({"repo":self.repo,"batch_key":self.batch,"head":head,"pr":pr,"run":ci.run,"attempt":ci.attempt});
        let mut command = self.command(&self.train);
        command.env("PG_IDEMPOTENCY_KEY", key(&request.to_string()));
        let (code, response) = invoke(command, 120, Some(&request), "train join")?;
        if code != 0 {
            return Err(format!("train join refused (exit {code})"));
        }
        exact_fields(&response, &request, "train join")?;
        let output: TrainJoin = serde_json::from_value(
            json!({"train":response["train"],"manifest":response["manifest"]}),
        )
        .map_err(|_| "train join missing manifest evidence")?;
        if output.train.trim().is_empty() || output.manifest.trim().is_empty() {
            return Err("train join missing manifest evidence".into());
        }
        Ok(output)
    }
}

#[cfg(test)]
#[path = "native_batch_services_tests.rs"]
mod tests;

#[path = "batch_claim_services.rs"]
mod launch_receipt;
pub(super) use launch_receipt::launch_owned;
