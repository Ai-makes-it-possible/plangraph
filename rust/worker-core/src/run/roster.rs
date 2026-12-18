//! Merge local receipts and host observations into one row per run.
use super::review_signal::is_origin_copy;
use serde_json::Value;
use std::collections::HashMap;

/// Preserve listing order and host diagnostics. A host's own observation takes
/// precedence over its mirror, which can retain roster metadata the host omitted.
pub fn deduplicate(rows: &mut Vec<Value>) {
    let mut indices = HashMap::new();
    let mut merged: Vec<Value> = Vec::with_capacity(rows.len());
    for row in rows.drain(..) {
        if let Some(id) = row["run_id"].as_str().filter(|id| !id.is_empty()) {
            if let Some(&index) = indices.get(id) {
                let prior: &mut Value = &mut merged[index];
                if is_origin_copy(prior) && !is_origin_copy(&row) {
                    let mut owner = row;
                    complete_metadata(&mut owner, prior);
                    *prior = owner;
                } else if !is_origin_copy(prior) && is_origin_copy(&row) {
                    complete_metadata(prior, &row);
                }
                continue;
            }
            indices.insert(id.to_owned(), merged.len());
        }
        merged.push(row);
    }
    *rows = merged;
}

/// Recover metadata omitted by the compact host projection without using a mirror's PID.
fn complete_metadata(owner: &mut Value, mirror: &Value) {
    for field in [
        "item_key",
        "item_keys",
        "push_ref",
        "run_kind",
        "role",
        "writer_place_released",
        "capacity_wait",
    ] {
        if owner[field].is_null() && !mirror[field].is_null() {
            owner[field] = mirror[field].clone();
        }
    }
}
