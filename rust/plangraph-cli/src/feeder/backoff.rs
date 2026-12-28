//! Feeder preview of the Keeper start budget.
use super::Transport;
use serde_json::{json, Value};

pub(super) mod discovery;
pub(super) use pg_worker_core::feeder::budget::{
    abandon, admitted, dispatch, reconcile, redacted, reserve, want_open_starts,
};

/// The Keeper's read-only projection of every item with feeder history.
pub(super) fn inspect(keeper: &dyn Transport) -> Result<Value, String> {
    let view = keeper.call("feeder_backoff?fmt=json&project=plangraph", None)?;
    if !view["items"].is_object() || !view["limits"].is_object() {
        return Err("keeper feeder_backoff response lacks items or limits".into());
    }
    Ok(view)
}

/// Drop the ready items the budget holds, one skip row each.
pub(super) fn filter(ready: &mut Value, view: &Value) -> Vec<Value> {
    let mut skipped = Vec::new();
    if let Some(items) = ready["items"].as_array_mut() {
        items.retain(|item| {
            let row = &view["items"][item["key"].as_str().unwrap_or_default()];
            if row["eligible"] != false {
                return true;
            }
            skipped.push(json!({"item_key":item["key"],"reason":row["reason"],
                "next_eligible":row["next_eligible"],"count":row["count"],"streak":row["streak"]}));
            false
        });
    }
    skipped
}

/// Observed counts of the ready items with history or a start in this tick, and the would-be count.
pub(super) fn report(keys: &[String], view: &Value, tick: &Value) -> Value {
    let started = ["would_start", "started"]
        .iter()
        .filter_map(|name| tick[*name].as_array())
        .flatten()
        .flat_map(|row| {
            row["item_keys"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![row["item_key"].clone()])
        })
        .collect::<Vec<_>>();
    let mut items = serde_json::Map::new();
    for key in keys {
        let seen = &view["items"][key];
        let selected = started.iter().any(|start| start == key);
        if seen.is_null() && !selected {
            continue;
        }
        let count = seen["count"].as_u64().unwrap_or(0);
        items.insert(
            key.clone(),
            json!({"count":count,"would_be_count":count + u64::from(selected),
                "streak":seen["streak"].as_u64().unwrap_or(0),"stopped":seen["stopped"],
                "next_eligible":seen["next_eligible"],"reason":seen["reason"],
                "eligible":seen["eligible"] != false}),
        );
    }
    json!({"limits":view["limits"],"items":items})
}
