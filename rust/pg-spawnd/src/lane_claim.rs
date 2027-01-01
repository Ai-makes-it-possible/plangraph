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

/// The authorized launch parent still holds the key's live lease, and the claim binding (if any) names its run.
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

impl Claims {
    /// Release every held claim whose release Keeper acknowledges, and delete the saved epochs
    /// once none is left.
    fn release_held(&mut self) {
        let Some(call) = self.call.clone() else {
            return;
        };
        if self.started || self.held.is_empty() {
            return;
        }
        self.held.retain(|key, epoch| {
            let failure = match call(Verb::Release(key, *epoch)) {
                // Keeper answers a release with the item key; anything else is no proof.
                Ok(answer) => answer.get("error").map(Value::to_string).or_else(|| {
                    (answer["key"] != *key)
                        .then(|| format!("Keeper did not acknowledge the release of {key}"))
                }),
                Err(error) => Some(error),
            };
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

impl Drop for Claims {
    fn drop(&mut self) {
        self.release_held();
    }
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
/// An answer that cannot be read refuses, override or not. A saved run-bound epoch needs
/// a matching run binding and a live lease.
pub fn take(
    call: Call,
    keys: &[String],
    held: &Held,
    override_requested: bool,
) -> Result<(Claims, bool), Refusal> {
    take_with_receipt(call, keys, held, override_requested, None)
}

/// Register saved epochs for release only after admission and any receipt write succeed.
fn take_with_receipt(
    call: Call,
    keys: &[String],
    held: &Held,
    override_requested: bool,
    file: Option<PathBuf>,
) -> Result<(Claims, bool), Refusal> {
    let mut claims = Claims {
        call: Some(call.clone()),
        held: BTreeMap::new(),
        bound: BTreeSet::new(),
        file: None,
        started: false,
    };
    let mut saved = BTreeMap::new();
    let mut overridden = false;
    for key in keys {
        let unknown = |error: String| Refusal {
            code: "keeper_claim_unknown",
            message: format!("keeper_claim_unknown: {key}: {error}"),
        };
        let own = held.own.get(key);
        let presented = held.presented.get(key);
        let parent = held.parent.get(key);
        if let Some(epoch) = own.or(presented) {
            let show = call(Verb::Show(key)).map_err(unknown)?;
            // A newer parent lease can cover a stale saved receipt through scope admission.
            if own.is_some()
                && presented.is_none()
                && show["epoch"].as_u64().is_some_and(|live| live > *epoch)
                && show["claim_run_id"].as_str().is_some_and(valid_run_id)
                && parent.is_some_and(|parent| {
                    matches!(
                        parent_holds(&show, parent, held.parent_run_id.as_deref()),
                        Ok(true)
                    )
                })
            {
                continue;
            }
            check_claim_binding(&show, held.run_id.as_deref()).map_err(unknown)?;
            let matches_epoch =
                show["state"] == "claimed" && show["epoch"].as_u64() == Some(*epoch);
            if matches_epoch && leased(&show) {
                if own.is_some() {
                    saved.insert(key.clone(), *epoch);
                    if show["claim_run_id"].as_str().is_some() {
                        claims.bound.insert(key.clone());
                    }
                }
                continue;
            }
            if own.is_some() {
                // Releasing and claiming through the legacy path would discard the run binding.
                if show["claim_run_id"].as_str().is_some() {
                    return Err(unknown(
                        "saved run-bound claim needs a live lease at its saved epoch".into(),
                    ));
                }
                if matches_epoch {
                    // The ordinary claim below can replace this run's lapsed legacy lease.
                    let _ = call(Verb::Release(key, *epoch));
                }
            }
        }
        if let Some(parent) = parent {
            let show = call(Verb::Show(key)).map_err(unknown)?;
            if leased(&show)
                && parent_holds(&show, parent, held.parent_run_id.as_deref()).map_err(unknown)?
            {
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
        match error.as_str() {
            Some(_) if is_claim_collision(&answer) => {
                let show = call(Verb::Show(key)).unwrap_or(Value::Null);
                let refusal = format!("lane_collision: {key} is held by {}", holder(&show));
                if !override_requested {
                    return Err(Refusal {
                        code: "lane_collision",
                        message: refusal,
                    });
                }
                eprintln!("lane guard: overridden {refusal}");
                overridden = true;
            }
            Some("bad_state" | "not_found") => {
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
    if let Some(file) = file.filter(|_| !saved.is_empty() || !claims.held.is_empty()) {
        let epochs: BTreeMap<_, _> = saved.iter().chain(&claims.held).collect();
        atomic_write_private(&file, json!(epochs).to_string().as_bytes()).map_err(|error| {
            Refusal {
                code: "lane_claim_save",
                message: format!("lane claim could not be saved: {error}"),
            }
        })?;
        claims.file = Some(file);
    }
    saved.append(&mut claims.held);
    claims.held = saved;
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
    let (claims, overridden) = take_with_receipt(
        call,
        &canonical_keys(&named),
        &held,
        reason.is_some(),
        Some(file),
    )
    .map_err(|refusal| refusal.message)?;
    if let Some(reason) = reason.filter(|_| overridden) {
        record["lane_override"] = json!(reason);
    }
    if !claims.bound.is_empty() || record.get("keeper_run_claims").is_some() {
        record["keeper_run_claims"] = json!(!claims.bound.is_empty());
        record["keeper_run_claim_keys"] = json!(claims.bound);
    }
    Ok(claims)
}

#[cfg(test)]
#[path = "lane_claim_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "lane_claim_saved_binding_tests.rs"]
mod saved_binding_tests;
