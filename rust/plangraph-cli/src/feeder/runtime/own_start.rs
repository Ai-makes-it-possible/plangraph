//! What the decision computed a second time, right before a spawn, leaves out: only what this tick
//! added itself. The claims of the start being judged, its row in the start record, its own
//! reservation of the start budget and the items the tick tried and could not take are left out
//! here and nowhere else.

use super::super::batch_admission::item_facts;
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub(in crate::feeder) struct OwnStart {
    /// The claimed items and the epoch of each claim.
    pub(in crate::feeder) claims: BTreeMap<String, u64>,
    /// The status file that names this start in the start record.
    pub(in crate::feeder) status: String,
    /// Items the tick tried and could not take: a refused claim, or files another claim holds.
    /// The tick does not choose them again, so neither does its second decision.
    pub(in crate::feeder) passed_over: BTreeSet<String>,
}

impl OwnStart {
    /// Read each claimed item afresh and put it among the ready ones as it was before the claim:
    /// open, one epoch earlier, listed as the Keeper lists an item with its work on record.
    pub(super) fn reopen(
        &self,
        keeper: &impl Transport,
        ready: &mut Value,
        snapshot: &Value,
    ) -> Result<(), String> {
        let rows = snapshot["items"]
            .as_array()
            .ok_or("Keeper snapshot missing items")?;
        let items = ready["items"].as_array_mut().ok_or("ready missing items")?;
        items.retain(|item| {
            let key = item["key"].as_str().unwrap_or_default();
            !self.claims.contains_key(key) && !self.passed_over.contains(key)
        });
        for (key, &epoch) in &self.claims {
            let row = rows
                .iter()
                .find(|row| row["key"].as_str() == Some(key))
                .ok_or_else(|| format!("claim_lost:{key}"))?;
            let mut item = item_facts(keeper, key, row)?;
            if item["state"] != "claimed" || item["epoch"] != epoch {
                return Err(format!("claim_lost:{key}"));
            }
            item["state"] = json!("open");
            item["epoch"] = json!(epoch.saturating_sub(1));
            let work = item["context"]["work_exists"].clone();
            let some = |name: &str| work[name].as_array().is_some_and(|rows| !rows.is_empty());
            if some("commits") {
                item["merged_on_default"] = json!(true);
            } else if some("prs") {
                item["prs"] = work["prs"].clone();
                item["state"] = json!("in_review");
            }
            items.push(item);
        }
        Ok(())
    }

    /// The start record without this start's row: neither the hour nor the token budget counts it.
    pub(super) fn leave_out_start(&self, rows: &mut Vec<Value>) {
        rows.retain(|row| row["status_path"] != self.status.as_str());
    }

    /// The start budget without what it says of the claimed items, which counts this start's
    /// reservation. The Keeper judges their budget when it grants the dispatch.
    pub(super) fn leave_out_budget(&self, view: &mut Value) {
        if let Some(items) = view["items"].as_object_mut() {
            items.retain(|key, _| !self.claims.contains_key(key));
        }
    }
}
