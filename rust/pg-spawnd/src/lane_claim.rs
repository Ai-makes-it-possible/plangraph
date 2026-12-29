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
pub use owner::Claims;
use pg_worker_core::run::record::valid_run_id;
use saved::{Checked, Current, Journal};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path, sync::Arc};

#[path = "lane_claim_owner.rs"]
mod owner;
#[path = "lane_claim_saved.rs"]
mod saved;

/// The claims a run took, beside its record: its resume uses them again.
const FILE: &str = "lane-claim.json";

/// The Keeper requests of the guard.
pub enum Verb<'a> {
    Claim(&'a str, Option<&'a str>),
    Show(&'a str),
    Release(&'a str, u64, Option<&'a str>),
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
}

/// Whether `show` is a claim whose lease still runs. A lease that cannot be read has lapsed.
pub(crate) fn leased(show: &Value) -> bool {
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

/// Report which saved claim could not be established.
fn unknown(key: &str, error: String) -> Refusal {
    Refusal {
        code: "keeper_claim_unknown",
        message: format!("keeper_claim_unknown: {key}: {error}"),
    }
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
    take_with_journal(call, keys, held, override_requested, None)
}

/// Resolve saved claims in request order with a durable checkpoint for bound returns.
fn take_with_journal(
    call: Call,
    keys: &[String],
    held: &Held,
    override_requested: bool,
    journal: Option<Journal>,
) -> Result<(Claims, bool), Refusal> {
    let mut checked = Checked::preflight(&call, keys, held, journal.as_ref())?;
    let mut claims = Claims::new(call.clone(), journal);
    let mut overridden = false;
    for key in keys {
        let unknown = |error: String| unknown(key, error);
        let current = checked.current(key, &call, held, claims.journal.as_ref())?;
        let changed = matches!(current, Current::ChangedBound);
        let retry = match current {
            Current::Existing { epoch, owned, show } => {
                if leased(&show) {
                    if owned {
                        claims.adopt(key, epoch, &show).map_err(unknown)?;
                    }
                    continue;
                }
                if owned {
                    claims.retire(&call, key, epoch, &show).map_err(unknown)?
                } else {
                    None
                }
            }
            Current::Retry { run, after } => Some((run, after)),
            Current::Fresh | Current::ChangedBound => None,
        };
        if let Some(parent) = held.parent.get(key) {
            let show = call(Verb::Show(key)).map_err(unknown)?;
            if leased(&show) && show["claimed_by"] == parent.as_str() {
                continue;
            }
        }
        if changed {
            return Err(unknown(
                "Keeper no longer confirms this saved bound claim".into(),
            ));
        }
        let bound = retry.as_ref().map(|(run, _)| run.as_str());
        let answer = call(Verb::Claim(key, bound)).map_err(unknown)?;
        let Some(error) = answer.get("error") else {
            let epoch = answer["epoch"].as_u64().filter(|epoch| *epoch > 0);
            let epoch = epoch.ok_or_else(|| unknown("claim answer has no epoch".into()))?;
            if let Some((run, after)) = &retry {
                if answer["key"] != key.as_str()
                    || answer["run_id"] != run.as_str()
                    || epoch <= *after
                {
                    return Err(unknown(
                        "Keeper did not confirm a new claim for this run".into(),
                    ));
                }
            }
            claims.acquired(key, epoch, retry.map(|(run, _)| run));
            continue;
        };
        let message = answer["msg"].as_str().unwrap_or_default();
        match error.as_str() {
            Some(_) if bound.is_none() && is_claim_collision(&answer) => {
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
            Some("bad_state" | "not_found") if bound.is_none() => {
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
    };
    let reason = card["lane_override_reason"]
        .as_str()
        .map(str::trim)
        .filter(|reason| !reason.is_empty() && !reason.chars().any(char::is_control));
    let journal = Journal::read(directory, held.run_id.as_deref())?;
    let (mut claims, overridden) = take_with_journal(
        call,
        &canonical_keys(&named),
        &held,
        reason.is_some(),
        Some(journal),
    )
    .map_err(|refusal| refusal.message)?;
    if let Some(reason) = reason.filter(|_| overridden) {
        record["lane_override"] = json!(reason);
    }
    claims.persist(file)?;
    Ok(claims)
}

#[cfg(test)]
#[path = "lane_claim_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "lane_claim_recovery_tests.rs"]
mod recovery_tests;
