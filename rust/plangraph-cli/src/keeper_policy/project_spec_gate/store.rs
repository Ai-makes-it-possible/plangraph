//! Admission decisions over Keeper's persisted confirmations, due list, refresh leases and claims.
//! Every function takes the ledger of the caller's open transaction and runs no Git command:
//! the Git reads of a key are done beforehand, as `Judged` and `Verified`.
use super::{evaluate, Confirmation, Evaluation, Tree};
use pg_worker_core::spec_gate::ENFORCED_BY_DEFAULT;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

mod counts;
mod refresh;
pub use counts::{counts, Counts, Lane};
pub use refresh::{lease, receipt, release, reserve, verify, Receipt, Reservation, Verified};

/// One key read on a pinned tip.
pub struct Judged {
    pub tree: Tree,
    pub found: Evaluation,
}

impl Judged {
    pub fn read(tree: Tree, key: &str) -> Self {
        let found = evaluate(&tree, key);
        Self { tree, found }
    }
}

/// Paths of the recorded proof, for the same packet, that are gone at the judged tip.
fn gone(ledger: &dyn Ledger, judged: &Judged, key: &str) -> Result<Vec<String>, String> {
    Ok(confirmation(ledger, key)?
        .map_or_else(Vec::new, |proof| proof.vanished(&judged.tree, item_id(key))))
}

/// The persisted rows, addressed by kind and canonical key.
pub trait Ledger {
    fn get(&self, kind: &str, key: &str) -> Result<Option<Value>, String>;
    fn put(&self, kind: &str, key: &str, value: &Value) -> Result<(), String>;
    fn remove(&self, kind: &str, key: &str) -> Result<(), String>;
    fn list(&self, kind: &str) -> Result<Vec<(String, Value)>, String>;
}

/// A process-local ledger for previews and fixtures.
#[derive(Default)]
pub struct MemLedger(RefCell<BTreeMap<(String, String), Value>>);

impl Ledger for MemLedger {
    fn get(&self, kind: &str, key: &str) -> Result<Option<Value>, String> {
        Ok(self.0.borrow().get(&(kind.into(), key.into())).cloned())
    }
    fn put(&self, kind: &str, key: &str, value: &Value) -> Result<(), String> {
        self.0
            .borrow_mut()
            .insert((kind.into(), key.into()), value.clone());
        Ok(())
    }
    fn remove(&self, kind: &str, key: &str) -> Result<(), String> {
        self.0.borrow_mut().remove(&(kind.into(), key.into()));
        Ok(())
    }
    fn list(&self, kind: &str) -> Result<Vec<(String, Value)>, String> {
        Ok(self
            .0
            .borrow()
            .iter()
            .filter(|((row, _), _)| row == kind)
            .map(|((_, key), value)| (key.clone(), value.clone()))
            .collect())
    }
}

/// The one setting per project: `enforce` or `notice`. Plangraph enforces unless set otherwise.
pub fn enforced(settings: &Value, project: &str) -> bool {
    match settings[project].as_str() {
        Some("enforce") => true,
        Some("notice") => false,
        _ => project == ENFORCED_BY_DEFAULT,
    }
}

/// An admission answer; `code` is `None` when the key may proceed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Verdict {
    pub code: Option<&'static str>,
    pub detail: String,
}

impl Verdict {
    fn admit(detail: &str) -> Self {
        Self {
            code: None,
            detail: detail.into(),
        }
    }
}

fn item_id(key: &str) -> &str {
    key.split_once(':').map_or(key, |(_, id)| id)
}

fn confirmation(ledger: &dyn Ledger, key: &str) -> Result<Option<Confirmation>, String> {
    Ok(ledger
        .get("confirmation", key)?
        .and_then(|row| serde_json::from_value(row).ok()))
}

/// Admit on a live confirmation, else take the full evaluation. `record` saves the confirmation
/// or the refresh-due entry; read-only callers leave the ledger as it is.
pub fn check(
    ledger: &dyn Ledger,
    judged: Result<&Judged, &str>,
    key: &str,
    now: f64,
    record: bool,
) -> Result<Verdict, String> {
    let judged = match judged {
        Ok(judged) => judged,
        Err(reason) => {
            return Ok(Verdict {
                code: Some("spec_gate_unavailable"),
                detail: reason.into(),
            })
        }
    };
    let proof = confirmation(ledger, key)?;
    let holds = |proof: &&Confirmation| proof.holds(&judged.tree, item_id(key), now);
    if let Some(proof) = proof.as_ref().filter(holds) {
        if record {
            ledger.remove("due", key)?;
        }
        // A receipted repair is not on main yet; its tip lets the launch carry it.
        return Ok(match proof.provenance.starts_with("refresh:") {
            true => Verdict::admit(&format!("receipt {}", proof.tip)),
            false => Verdict::admit("confirmed"),
        });
    }
    let mut found = judged.found.clone();
    // A path the last proof saw stays missing, even when it was absent at the recorded base.
    for path in gone(ledger, judged, key)? {
        if found.code.is_none() {
            (found.code, found.reason) = (Some("spec_stale"), "spec_moved".into());
        }
        if !found.missing.iter().any(|named| named.starts_with(&path)) {
            found.missing.push(path);
        }
    }
    let Some(code) = found.code else {
        if record {
            let proof = Confirmation {
                tip: judged.tree.tip.clone(),
                slots: found.slots,
                base: found.base.unwrap_or_default(),
                present: found.present,
                at: now,
                provenance: "evaluation".into(),
            };
            ledger.put("confirmation", key, &json!(proof))?;
            ledger.remove("due", key)?;
        }
        return Ok(Verdict::admit("current"));
    };
    let detail = found.detail();
    if record {
        ledger.put("due", key, &json!({"code":code,"detail":detail,"at":now}))?;
    }
    Ok(Verdict {
        code: Some(code),
        detail,
    })
}

/// The holder, epoch, batch and ran-mark of the latest claim the gate saw.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Claimed {
    pub holder: String,
    pub epoch: i64,
    pub batch: Vec<String>,
    pub started: bool,
}

fn claimed(ledger: &dyn Ledger, key: &str) -> Result<Option<Claimed>, String> {
    Ok(ledger
        .get("claim", key)?
        .and_then(|row| serde_json::from_value(row).ok()))
}

/// Facts about a claim request that the item row does not carry.
pub struct Request<'a> {
    pub holder: &'a str,
    /// Every key of this claim call.
    pub batch: &'a [String],
    /// The previous lease ended by expiry, not by a release.
    pub lapsed: bool,
    /// Keeper holds run evidence for the previous claim.
    pub ran: bool,
}

/// Whether this is the same holder recovering a lapsed lease of the same started batch.
pub fn continues(ledger: &dyn Ledger, key: &str, request: &Request) -> Result<bool, String> {
    Ok(claimed(ledger, key)?.is_some_and(|previous| {
        previous.holder == request.holder
            && request.lapsed
            && (previous.started || request.ran)
            && previous.batch.iter().collect::<BTreeSet<_>>() == request.batch.iter().collect()
    }))
}

/// Admit a new implementation claim of a lane.
pub fn claim(
    ledger: &dyn Ledger,
    judged: Result<&Judged, &str>,
    key: &str,
    request: &Request,
    now: f64,
) -> Result<Verdict, String> {
    if continues(ledger, key, request)? {
        return Ok(Verdict::admit("continuation"));
    }
    check(ledger, judged, key, now, true)
}

/// Bind the granted epoch; a continuation keeps the batch and ran-mark of the original claim.
pub fn record_claim(
    ledger: &dyn Ledger,
    key: &str,
    request: &Request,
    epoch: i64,
    continuation: bool,
) -> Result<(), String> {
    let previous = claimed(ledger, key)?.filter(|_| continuation);
    let row = Claimed {
        holder: request.holder.into(),
        epoch,
        batch: previous.map_or_else(|| request.batch.to_vec(), |previous| previous.batch),
        started: continuation,
    };
    ledger.put("claim", key, &json!(row))
}

/// The live claim of a lane and the principal asking about it.
pub struct Held<'a> {
    pub epoch: i64,
    pub holder: &'a str,
    pub delegate: Option<&'a str>,
    pub asker: &'a str,
}

/// Admit a launch: the holder's started work of the current epoch continues, anything else needs
/// a current spec.
pub fn launch(
    ledger: &dyn Ledger,
    judged: Result<&Judged, &str>,
    key: &str,
    held: Option<&Held>,
    ran: bool,
    now: f64,
) -> Result<Verdict, String> {
    let own = held.filter(|held| held.asker == held.holder || held.delegate == Some(held.asker));
    if let Some(held) = own {
        let marked =
            claimed(ledger, key)?.is_some_and(|row| row.started && row.epoch == held.epoch) || ran;
        if marked {
            return Ok(Verdict::admit("started"));
        }
    }
    check(ledger, judged, key, now, false)
}

/// Mark every claim live at activation as started, with its batch, once.
pub fn cutover(ledger: &dyn Ledger, live: &[(String, Claimed)]) -> Result<bool, String> {
    if ledger.get("cutover", "")?.is_some() {
        return Ok(false);
    }
    for (key, row) in live {
        ledger.put("claim", key, &json!(row))?;
    }
    ledger.put("cutover", "", &json!({"claims":live.len()}))?;
    Ok(true)
}
