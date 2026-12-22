//! Admission decisions over Keeper's persisted confirmations, due list, refresh leases and claims.
//! Every function takes the ledger of the caller's open transaction.
use super::{evaluate, spec_paths, Confirmation, Slots, Tree};
use pg_worker_core::spec_gate::ENFORCED_BY_DEFAULT;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap};

mod counts;
pub use counts::{counts, Counts, Lane};

/// A refresh reservation or spec lease expires after this long.
const RESERVATION_SECONDS: f64 = 3600.0;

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

/// Admit on a live confirmation, else evaluate in full. `record` saves the confirmation or the
/// refresh-due entry; read-only callers leave the ledger as it is.
pub fn check(
    ledger: &dyn Ledger,
    tree: Result<&Tree, &str>,
    key: &str,
    now: f64,
    record: bool,
) -> Result<Verdict, String> {
    let tree = match tree {
        Ok(tree) => tree,
        Err(reason) => {
            return Ok(Verdict {
                code: Some("spec_gate_unavailable"),
                detail: reason.into(),
            })
        }
    };
    let id = item_id(key);
    if let Some(proof) = confirmation(ledger, key)?.filter(|proof| proof.holds(tree, id, now)) {
        if record {
            ledger.remove("due", key)?;
        }
        // A receipted repair is not on main yet; its tip lets the launch carry it.
        return Ok(match proof.provenance.starts_with("refresh:") {
            true => Verdict::admit(&format!("receipt {}", proof.tip)),
            false => Verdict::admit("confirmed"),
        });
    }
    let found = evaluate(tree, id);
    let Some(code) = found.code else {
        if record {
            let proof = Confirmation {
                tip: tree.tip.clone(),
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
            && (previous.batch.is_empty()
                || request.batch.iter().all(|k| previous.batch.contains(k)))
    }))
}

/// Admit a new implementation claim of a lane.
pub fn claim(
    ledger: &dyn Ledger,
    tree: Result<&Tree, &str>,
    key: &str,
    request: &Request,
    now: f64,
) -> Result<Verdict, String> {
    if continues(ledger, key, request)? {
        return Ok(Verdict::admit("continuation"));
    }
    check(ledger, tree, key, now, true)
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

/// Admit a launch: started work of the current epoch continues, anything else needs a current spec.
pub fn launch(
    ledger: &dyn Ledger,
    tree: Result<&Tree, &str>,
    key: &str,
    claimed_epoch: Option<i64>,
    ran: bool,
    now: f64,
) -> Result<Verdict, String> {
    if let Some(epoch) = claimed_epoch {
        let marked =
            claimed(ledger, key)?.is_some_and(|row| row.started && row.epoch == epoch) || ran;
        if marked {
            return Ok(Verdict::admit("started"));
        }
    }
    check(ledger, tree, key, now, false)
}

/// Mark every claim live at activation as started, once.
pub fn cutover(ledger: &dyn Ledger, live: &[(String, String, i64)]) -> Result<bool, String> {
    if ledger.get("cutover", "")?.is_some() {
        return Ok(false);
    }
    for (key, holder, epoch) in live {
        let row = Claimed {
            holder: holder.clone(),
            epoch: *epoch,
            batch: Vec::new(),
            started: true,
        };
        ledger.put("claim", key, &json!(row))?;
    }
    ledger.put("cutover", "", &json!({"claims":live.len()}))?;
    Ok(true)
}

fn active(row: &Value, now: f64) -> bool {
    row["at"]
        .as_f64()
        .is_some_and(|at| now - at < RESERVATION_SECONDS)
}

/// The keys this run now owns and the keys another active run already covers.
#[derive(Debug, Serialize)]
pub struct Reservation {
    pub run: String,
    pub owned: Vec<String>,
    pub joined: BTreeMap<String, String>,
}

/// Reserve one refresh run for the keys no active run covers.
pub fn reserve(
    ledger: &dyn Ledger,
    keys: &[String],
    run: &str,
    now: f64,
) -> Result<Reservation, String> {
    let mut answer = Reservation {
        run: run.into(),
        owned: Vec::new(),
        joined: BTreeMap::new(),
    };
    for key in keys {
        match ledger.get("refresh", key)?.filter(|row| active(row, now)) {
            Some(row) if row["run"] != run => {
                let other = row["run"].as_str().unwrap_or_default();
                answer.joined.insert(key.clone(), other.into());
            }
            _ => {
                ledger.put("refresh", key, &json!({"run":run,"at":now,"batch":keys}))?;
                answer.owned.push(key.clone());
            }
        }
    }
    Ok(answer)
}

/// Grant the spec-only lease of one key; it covers the three spec files and nothing else.
pub fn lease(
    ledger: &dyn Ledger,
    key: &str,
    holder: &str,
    run: &str,
    now: f64,
) -> Result<[String; 3], String> {
    if let Some(row) = ledger.get("spec_lease", key)?.filter(|r| active(r, now)) {
        if row["holder"] != holder || row["run"] != run {
            return Err(format!("{key}: another spec lease is active"));
        }
    }
    let row = json!({"holder":holder,"run":run,"at":now});
    ledger.put("spec_lease", key, &row)?;
    Ok(spec_paths(item_id(key)))
}

/// What a refresh run reports for one repaired key with unchanged design.
#[derive(Debug, Deserialize, Serialize)]
pub struct Receipt {
    pub key: String,
    pub run: String,
    pub tip: String,
    pub slots: Slots,
    pub paths: Vec<String>,
}

/// Turn a verified refresh of the current main packet into a confirmation.
pub fn receipt(
    ledger: &dyn Ledger,
    tree: &Tree,
    receipt: &Receipt,
    holder: &str,
    now: f64,
) -> Result<(), String> {
    let Receipt {
        key,
        run,
        tip,
        slots,
        paths,
    } = receipt;
    ledger
        .get("spec_lease", key)?
        .filter(|row| active(row, now) && row["holder"] == holder && row["run"] == *run)
        .ok_or_else(|| format!("{key}: the run holds no spec lease"))?;
    let id = item_id(key);
    if slots.md.is_none() || *slots != tree.slots(id) {
        return Err(format!("{key}: the spec on main is not the refreshed one"));
    }
    if !super::git(&tree.repo, &["merge-base", "--is-ancestor", tip, &tree.tip])
        .is_ok_and(|(status, _)| status == Some(0))
    {
        return Err(format!("{key}: the refreshed tip is not on main"));
    }
    if !evaluate(tree, id).missing.is_empty() {
        return Err(format!(
            "{key}: declared paths vanished; the design changed"
        ));
    }
    let proof = Confirmation {
        tip: tip.clone(),
        slots: slots.clone(),
        base: tip.clone(),
        present: paths
            .iter()
            .filter(|path| tree.has(path))
            .cloned()
            .collect(),
        at: now,
        provenance: format!("refresh:{run}:{holder}"),
    };
    ledger.put("confirmation", key, &json!(proof))?;
    ledger.remove("due", key)?;
    ledger.remove("spec_lease", key)
}

/// Drop what a finished run still holds, and keep the time of a five-key run.
pub fn release(
    ledger: &dyn Ledger,
    run: &str,
    elapsed_ms: Option<(usize, u64)>,
) -> Result<(), String> {
    for kind in ["refresh", "spec_lease"] {
        for (key, row) in ledger.list(kind)? {
            if row["run"] == run {
                ledger.remove(kind, &key)?;
            }
        }
    }
    if let Some((5, elapsed)) = elapsed_ms {
        ledger.put("timing", "five_key_refresh", &json!({"elapsed_ms":elapsed}))?;
    }
    Ok(())
}
