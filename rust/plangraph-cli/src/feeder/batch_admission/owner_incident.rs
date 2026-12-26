//! An active protected decision can authorize exactly one P10 incident.
use super::{selection::Prerequisites, Env};
use crate::feeder::grant;
use pg_worker_core::review_run::valid_decision;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    OwnerIncident,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerIncident {
    reason: Reason,
    decision_id: String,
}

impl OwnerIncident {
    /// Accept the typed exception only for a singleton whose native run will record it.
    pub(super) fn parse(card: &Value, count: usize, value: &Value) -> Result<Self, String> {
        if count != 1 || card["run_kind"] != "native-codex" {
            return Err("batch_size: owner_incident requires one native writer item".into());
        }
        let exception: Self = serde_json::from_value(value.clone())
            .map_err(|_| "batch_size: invalid owner_incident exception")?;
        if !valid_decision(&exception.decision_id) {
            return Err("batch_size: owner_incident decision_id must be D-<number>".into());
        }
        Ok(exception)
    }

    /// Bind the receipt to the item's stored priority and an exact mention in an active decision.
    pub(super) fn verify(
        self,
        env: &Env,
        snapshot: &Value,
        keys: &BTreeSet<String>,
    ) -> Result<Value, String> {
        let key = keys.first().ok_or("batch_size: missing incident key")?;
        let id = &self.decision_id;
        let item = Prerequisites::read(snapshot)?.member(key);
        if item.and_then(|row| row["priority"].as_i64()) != Some(10) {
            return Err(format!("batch_size: {id} requires {key} to be P10"));
        }
        let cell = grant::cell(env, id, None)
            .map_err(|reason| format!("batch_size: owner_incident {id} for {key}: {reason}"))?;
        let names_key = cell
            .split(|ch: char| !ch.is_ascii_alphanumeric() && !"._:-".contains(ch))
            .any(|token| token == key);
        if !names_key {
            return Err(format!(
                "batch_size: owner_incident {id} does not name {key}"
            ));
        }
        Ok(json!({"batch_exception":self,"batch_exception_count":1}))
    }
}
