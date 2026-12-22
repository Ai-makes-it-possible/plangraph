//! The refresh run: its reservation, the spec-only lease, the receipt and the release. Each is
//! bound to the run and the principal that reserved it.
use super::super::{card_scope, git, spec_paths, Confirmation, Slots, Tree};
use super::{confirmation, item_id, Ledger};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// A refresh reservation or spec lease expires after this long.
const RESERVATION_SECONDS: f64 = 3600.0;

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

/// Reserve one refresh run of `holder` for the keys no active run covers.
pub fn reserve(
    ledger: &dyn Ledger,
    keys: &[String],
    run: &str,
    holder: &str,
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
                let row = json!({"run":run,"holder":holder,"at":now,"batch":keys});
                ledger.put("refresh", key, &row)?;
                answer.owned.push(key.clone());
            }
        }
    }
    Ok(answer)
}

/// Grant the spec-only lease of one key of the holder's run; it covers the three spec files and
/// nothing else.
pub fn lease(
    ledger: &dyn Ledger,
    key: &str,
    holder: &str,
    run: &str,
    now: f64,
) -> Result<[String; 3], String> {
    let (_, id) = crate::spec::key_parts(key)?;
    let owns = |row: &Value| row["holder"] == holder && row["run"] == run;
    ledger
        .get("refresh", key)?
        .filter(|row| active(row, now) && owns(row))
        .ok_or_else(|| format!("{key}: not a key of this refresh run"))?;
    if let Some(row) = ledger.get("spec_lease", key)?.filter(|r| active(r, now)) {
        if !owns(&row) {
            return Err(format!("{key}: another spec lease is active"));
        }
    }
    let row = json!({"holder":holder,"run":run,"at":now});
    ledger.put("spec_lease", key, &row)?;
    Ok(spec_paths(id))
}

/// What a refresh run reports for one repaired key with unchanged design.
#[derive(Debug, Deserialize, Serialize)]
pub struct Receipt {
    pub key: String,
    pub run: String,
    pub tip: String,
    pub slots: Slots,
}

/// The packet at a receipt's tip, read and repaired by Keeper itself.
pub struct Verified {
    pub tip: String,
    pub slots: Slots,
    /// Declared paths of the repaired card that exist at that tip.
    pub present: Vec<String>,
}

/// Repeat the repair at `tip`, a commit of the current main: a packet Keeper cannot repair
/// itself is not confirmed, and the declared paths are its own reading.
pub fn verify(current: &Tree, tip: &str, key: &str) -> Result<Verified, String> {
    let full = tip.len() == 40 && tip.bytes().all(|byte| byte.is_ascii_hexdigit());
    let landed = full
        && git(
            &current.repo,
            &["merge-base", "--is-ancestor", tip, &current.tip],
        )
        .is_ok_and(|(status, _)| status == Some(0));
    if !landed {
        return Err(format!("{key}: the refreshed tip is not on main"));
    }
    let (project, id) = crate::spec::key_parts(key)?;
    let tree = Tree::read(&current.repo, tip)?;
    let [_, card, _] = crate::spec::refresh::repair(&tree, id, project)?;
    Ok(Verified {
        tip: tree.tip.clone(),
        slots: tree.slots(id),
        present: card_scope(&card, id)
            .unwrap_or_default()
            .into_iter()
            .filter(|path| tree.has(path))
            .collect(),
    })
}

/// Turn a verified refresh of the current main packet into a confirmation. The receipt is kept,
/// so a retry after a lost response gets the same answer.
pub fn receipt(
    ledger: &dyn Ledger,
    current: &Tree,
    verified: Result<&Verified, &str>,
    receipt: &Receipt,
    holder: &str,
    now: f64,
) -> Result<(), String> {
    let Receipt {
        key,
        run,
        tip,
        slots,
    } = receipt;
    let saved = json!({"run":run,"tip":tip,"holder":holder,"slots":slots});
    if ledger.get("receipt", key)?.as_ref() == Some(&saved) {
        return Ok(());
    }
    let verified = verified.map_err(str::to_owned)?;
    ledger
        .get("spec_lease", key)?
        .filter(|row| active(row, now) && row["holder"] == holder && row["run"] == *run)
        .ok_or_else(|| format!("{key}: the run holds no spec lease"))?;
    let id = item_id(key);
    if slots.md.is_none() || *slots != current.slots(id) || verified.slots != *slots {
        return Err(format!("{key}: the spec on main is not the refreshed one"));
    }
    let lost = verified.present.iter().any(|path| !current.has(path))
        || confirmation(ledger, key)?.is_some_and(|proof| !proof.vanished(current, id).is_empty());
    if verified.tip != *tip || lost {
        return Err(format!(
            "{key}: declared paths vanished; the design changed"
        ));
    }
    let proof = Confirmation {
        tip: tip.clone(),
        slots: slots.clone(),
        base: tip.clone(),
        present: verified.present.clone(),
        at: now,
        provenance: format!("refresh:{run}:{holder}"),
    };
    ledger.put("confirmation", key, &json!(proof))?;
    ledger.put("receipt", key, &saved)?;
    ledger.remove("due", key)?;
    ledger.remove("spec_lease", key)
}

/// Drop what the holder's finished run still holds. The time of a receipted five-key run is
/// Keeper's own measurement from the reservation on.
pub fn release(ledger: &dyn Ledger, run: &str, holder: &str, now: f64) -> Result<(), String> {
    let mut five_from = None;
    for kind in ["refresh", "spec_lease"] {
        for (key, row) in ledger.list(kind)? {
            if row["run"] != run || row["holder"] != holder {
                continue;
            }
            if row["batch"]
                .as_array()
                .is_some_and(|batch| batch.len() == 5)
            {
                five_from = row["at"].as_f64();
            }
            ledger.remove(kind, &key)?;
        }
    }
    let receipted = ledger
        .list("receipt")?
        .iter()
        .any(|(_, row)| row["run"] == run);
    if let Some(at) = five_from.filter(|_| receipted) {
        let elapsed = ((now - at) * 1000.0).round().max(0.0) as u64;
        ledger.put("timing", "five_key_refresh", &json!({"elapsed_ms":elapsed}))?;
    }
    Ok(())
}
