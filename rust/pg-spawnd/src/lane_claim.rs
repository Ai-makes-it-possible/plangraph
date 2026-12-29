//! Claim-then-start: the Keeper's item claim lets one writer start for a key across hosts.
//!
//! The order of a start is: local checks, Keeper claim, start. The claim is a compare-and-set
//! on the Keeper, so it also serializes two starts on one host. A start that fails releases
//! its claims; a crashed one leaves them to their lease. `plangraph claim-heartbeat` renews
//! the claims that have a live run behind them.
//!
//! A claim is used again only while its lease runs: a lapsed one may be freed at any time.

use crate::{
    lane_guard::{canonical_keys, normalize, valid_key, Refusal},
    record_file::read_json,
};
use chrono::{DateTime, Utc};
use pg_worker_core::run::{record::valid_run_id, record_io::atomic_write_private};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The claims a run took, beside its record: its resume uses them again.
pub const FILE: &str = "lane-claim.json";

/// The Keeper requests of the guard.
pub enum Verb<'a> {
    Claim(&'a str),
    Show(&'a str),
    Release(&'a str, u64),
}

/// One login at the Keeper.
pub type Call = Arc<dyn Fn(Verb<'_>) -> Result<Value, String> + Send + Sync>;

/// Claims a launch already holds, by key.
#[derive(Default)]
pub struct Held {
    /// The run being started, from its launch record.
    pub run_id: Option<String>,
    /// The launcher's own claims: used, never released here.
    pub presented: BTreeMap<String, u64>,
    /// Claims an earlier attempt of this run took: used and released at its end.
    pub own: BTreeMap<String, u64>,
    /// Keys a scope addition admitted on the claim of the launch parent, by that principal:
    /// used while it holds them, never released here.
    pub parent: BTreeMap<String, String>,
    /// The recorded launch parent's run, independent of the run being started.
    pub parent_run_id: Option<String>,
}

/// Whether `show` is a claim whose lease still runs. A lease that cannot be read has lapsed.
pub fn leased(show: &Value) -> bool {
    show["state"] == "claimed"
        && show["lease_until"]
            .as_str()
            .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            .is_some_and(|until| until > Utc::now())
}

/// An epoch alone proves ownership only for a claim with no run binding.
pub(crate) fn check_claim_binding(show: &Value, run_id: Option<&str>) -> Result<(), String> {
    let Some(binding) = show
        .get("claim_run_id")
        .filter(|_| matches!(show["state"].as_str(), Some("claimed" | "in_review")))
    else {
        return Ok(());
    };
    match binding.as_str().filter(|run| valid_run_id(run)) {
        Some(bound) if Some(bound) == run_id => Ok(()),
        _ => Err("claim run binding is unreadable or names another run".into()),
    }
}

/// Check the current holder and any persisted run binding for a scope grant.
pub fn parent_holds(show: &Value, principal: &str, run_id: Option<&str>) -> Result<bool, String> {
    if !leased(show) || show["claimed_by"] != principal {
        return Ok(false);
    }
    check_claim_binding(show, run_id)?;
    Ok(true)
}

/// The claims one start releases when it is dropped.
#[derive(Default)]
pub struct Claims {
    call: Option<Call>,
    held: BTreeMap<String, u64>,
    bound: BTreeSet<String>,
    file: Option<PathBuf>,
    /// A writer may be running: a drop leaves the claims to their lease.
    started: bool,
}

impl std::fmt::Debug for Claims {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Claims")
            .field("held", &self.held)
            .finish()
    }
}

impl Claims {
    /// The epochs of the claims this start releases.
    pub fn epochs(&self) -> &BTreeMap<String, u64> {
        &self.held
    }

    /// Whether the watcher must maintain this run's claims.
    pub fn has_bound_epochs(&self) -> bool {
        !self.bound.is_empty()
    }

    /// Save acknowledged epochs and the subset maintained under this run ID.
    pub fn persist(&mut self, file: PathBuf, record: &mut Value) -> Result<(), String> {
        if !self.held.is_empty() {
            atomic_write_private(&file, json!(self.held).to_string().as_bytes())
                .map_err(|error| format!("lane claim could not be saved: {error}"))?;
            self.file = Some(file);
        }
        if !self.bound.is_empty() || record.get("keeper_run_claims").is_some() {
            record["keeper_run_claims"] = json!(!self.bound.is_empty());
            record["keeper_run_claim_keys"] = json!(self.bound);
        }
        Ok(())
    }

    /// The writer keeps running or keeps its keys: leave the claims to their lease.
    pub fn keep(mut self) {
        self.started = true;
    }

    /// From here a writer may be running, so a drop no longer releases.
    pub fn started(&mut self) {
        self.started = true;
    }

    /// The writer is known to have stopped: release the claims.
    pub fn release(mut self) {
        self.started = false;
    }

    /// End a supervised run: a stopped writer keeps its keys, any other end releases them.
    pub fn end(self, record: &Value) {
        if record["status"] == "stopped" {
            self.keep();
        }
    }
}

impl Drop for Claims {
    fn drop(&mut self) {
        let Some(call) = self.call.clone() else {
            return;
        };
        if self.started || self.held.is_empty() {
            return;
        }
        self.held.retain(|key, epoch| {
            let failure = release_epoch(&call, key, *epoch).err();
            if let Some(error) = &failure {
                eprintln!("lane guard: claim on {key} stays until its lease ends: {error}");
            }
            failure.is_some()
        });
        if let Some(file) = self.file.as_ref().filter(|_| self.held.is_empty()) {
            let _ = fs::remove_file(file);
        }
    }
}

/// Keep the saved epoch until Keeper acknowledges the key or confirms its claim ended.
pub fn release_epoch(call: &Call, key: &str, epoch: u64) -> Result<(), String> {
    if call(Verb::Release(key, epoch))
        .is_ok_and(|reply| reply["key"] == key && reply.get("error").is_none())
    {
        return Ok(());
    }
    if call(Verb::Show(key)).is_ok_and(|item| returned_epoch(&item, key, epoch)) {
        return Ok(());
    }
    Err("Keeper did not confirm release".into())
}

/// A newer epoch, or a known item with no active claimant, settles a saved return.
pub fn returned_epoch(item: &Value, key: &str, epoch: u64) -> bool {
    item["key"] == key
        && item["epoch"].as_u64().is_some_and(|seen| {
            seen > epoch
                || (seen == epoch
                    && match item["state"].as_str() {
                        Some("open" | "done" | "cancelled") => true,
                        Some(
                            "parked" | "waiting" | "failed" | "needs_input" | "ready" | "running",
                        ) => {
                            matches!(item.get("claimed_by"), Some(Value::Null))
                                || item["claimed_by"].as_str() == Some("")
                        }
                        _ => false,
                    })
        })
}

/// Read a card's caller-supplied claims. Only a nonempty, valid map supplies epochs.
pub fn supplied(card: &Value) -> Result<Option<BTreeMap<String, u64>>, Refusal> {
    let epochs = presented(&card["claim_epochs"])?;
    Ok((!epochs.is_empty()).then_some(epochs))
}

/// Validate a map of positive claim epochs by item key.
pub fn presented(value: &Value) -> Result<BTreeMap<String, u64>, Refusal> {
    let invalid = || Refusal {
        code: "batch_input",
        message: "claim_epochs must be positive claim epochs by item key".into(),
    };
    if value.is_null() {
        return Ok(BTreeMap::new());
    }
    value
        .as_object()
        .ok_or_else(invalid)?
        .iter()
        .map(|(key, epoch)| {
            let epoch = epoch.as_u64().filter(|epoch| *epoch > 0);
            epoch
                .filter(|_| valid_key(key))
                .map(|epoch| (normalize(key), epoch))
                .ok_or_else(invalid)
        })
        .collect()
}

/// Describe a Keeper claim when the claiming principal, epoch and lease are the only evidence.
pub fn holder(show: &Value) -> String {
    describe_holder(show, "")
}

/// Describe the holder of a Keeper claim without an attached run receipt.
pub fn launch_holder(show: &Value) -> String {
    describe_holder(show, ", run not known yet")
}

/// Format the claims named by the lane checks.
fn describe_holder(show: &Value, hint: &str) -> String {
    let text = |field: &str| {
        show[field]
            .as_str()
            .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
            .unwrap_or("unknown")
    };
    let epoch = show["epoch"]
        .as_u64()
        .map_or_else(|| "unknown".into(), |epoch| epoch.to_string());
    format!(
        "claim of {} (epoch {epoch}, lease until {}{hint})",
        text("claimed_by"),
        text("lease_until")
    )
}

/// Identify a claim refusal for an item that Keeper already granted to another caller.
pub fn is_claim_collision(row: &Value) -> bool {
    row["error"] == "conflict"
        && row["msg"]
            .as_str()
            .is_some_and(|message| message.ends_with("already claimed"))
}

/// Claim every key, all or none. A key another writer claimed refuses unless an override was
/// asked for, which then starts beside the holder; the returned bit says it was needed. A key
/// the Keeper cannot claim (not open, unfinished dependencies, not an item) starts unclaimed.
/// An answer that cannot be read refuses, override or not.
pub fn take(
    call: Call,
    keys: &[String],
    held: &Held,
    override_requested: bool,
) -> Result<(Claims, bool), Refusal> {
    let mut claims = Claims::default();
    claims.call = Some(call.clone());
    let mut overridden = false;
    for key in keys {
        let unknown = |error: String| Refusal {
            code: "keeper_claim_unknown",
            message: format!("keeper_claim_unknown: {key}: {error}"),
        };
        let own = held.own.get(key);
        let presented = held.presented.get(key);
        if let Some(epoch) = own.or(presented) {
            let show = call(Verb::Show(key)).map_err(unknown)?;
            let same_epoch = show["state"] == "claimed" && show["epoch"].as_u64() == Some(*epoch);
            if presented.is_some() || same_epoch {
                check_claim_binding(&show, held.run_id.as_deref()).map_err(unknown)?;
            }
            if same_epoch {
                if leased(&show) {
                    if own.is_some() {
                        claims.held.insert(key.clone(), *epoch);
                        if show.get("claim_run_id").is_some() {
                            claims.bound.insert(key.clone());
                        }
                    }
                    continue;
                }
                // This run's own lapsed claim is given back, so that the claim below starts a
                // fresh lease. If that fails, the claim below is refused.
                if own.is_some() {
                    let _ = call(Verb::Release(key, *epoch));
                }
            }
        }
        if let Some(parent) = held.parent.get(key) {
            let show = call(Verb::Show(key)).map_err(unknown)?;
            if parent_holds(&show, parent, held.parent_run_id.as_deref()).map_err(unknown)? {
                continue;
            }
        }
        let answer = call(Verb::Claim(key)).map_err(unknown)?;
        let Some(error) = answer.get("error") else {
            let epoch = answer["epoch"].as_u64().filter(|epoch| *epoch > 0);
            let epoch = epoch.ok_or_else(|| unknown("claim answer has no epoch".into()))?;
            claims.held.insert(key.clone(), epoch);
            if answer["run_id"].is_string() {
                claims.bound.insert(key.clone());
            }
            continue;
        };
        let message = answer["msg"].as_str().unwrap_or_default();
        let strict = answer["requires_run_grant"] == true;
        match error.as_str() {
            Some(_) if is_claim_collision(&answer) => {
                let show = call(Verb::Show(key)).unwrap_or(Value::Null);
                let refusal = format!("lane_collision: {key} is held by {}", holder(&show));
                if strict || !override_requested {
                    return Err(Refusal {
                        code: "lane_collision",
                        message: refusal,
                    });
                }
                eprintln!("lane guard: overridden {refusal}");
                overridden = true;
            }
            Some("bad_state" | "not_found") if !strict => {
                eprintln!("lane guard: no claim on {key}: {message}");
            }
            Some(error) => {
                return Err(Refusal {
                    code: "keeper_claim_refused",
                    message: format!("keeper_claim_refused: {key}: {error}: {message}"),
                });
            }
            None => return Err(unknown("claim answer is malformed".into())),
        }
    }
    Ok((claims, overridden))
}

/// The claim of one supervised writer run, taken before its writer starts. Only a card the
/// lane guard admitted claims; without a Keeper login (PG_URL unset) nothing does. An override
/// that the claim needed is written into the record. `parent` is `Held::parent`.
pub fn for_run(
    call: Option<Call>,
    directory: &Path,
    card: &Value,
    record: &mut Value,
    parent: BTreeMap<String, String>,
) -> Result<Claims, String> {
    let Some(call) = call.filter(|_| card["lane_admitted"] == true) else {
        return Ok(Claims::default());
    };
    let named: Vec<String> = [&card["item_keys"], &record["item_keys"]]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .filter(|key| valid_key(key))
        .map(str::to_owned)
        .collect();
    let file = directory.join(FILE);
    let held = Held {
        run_id: record["run_id"].as_str().map(str::to_owned),
        presented: supplied(card)
            .map_err(|refusal| refusal.message)?
            .unwrap_or_default(),
        // An unreadable file names no claim: the Keeper then refuses the key as claimed.
        own: read_json(&file)
            .ok()
            .and_then(|value| presented(&value).ok())
            .unwrap_or_default(),
        parent,
        parent_run_id: record["keeper_parent_run_id"].as_str().map(str::to_owned),
    };
    let reason = card["lane_override_reason"]
        .as_str()
        .map(str::trim)
        .filter(|reason| !reason.is_empty() && !reason.chars().any(char::is_control));
    let (mut claims, overridden) = take(call, &canonical_keys(&named), &held, reason.is_some())
        .map_err(|refusal| refusal.message)?;
    if let Some(reason) = reason.filter(|_| overridden) {
        record["lane_override"] = json!(reason);
    }
    claims.persist(file, record)?;
    Ok(claims)
}

#[cfg(test)]
#[path = "lane_claim_tests.rs"]
mod tests;
