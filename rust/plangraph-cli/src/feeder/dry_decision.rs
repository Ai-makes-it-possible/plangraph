//! Batch identities for held and simulated dry tick decisions.

use super::{Task, WRITER_LEG};
use serde_json::{json, Value};

/// Describe the first batch stopped by admission, in selector order.
pub(super) fn refused(batch: &[Task], host: &str, reason: &str) -> Value {
    json!({
        "item_keys": batch.iter().map(|task| &task.key).collect::<Vec<_>>(),
        "host": host,
        "leg": WRITER_LEG,
        "reason": reason,
    })
}

/// Read a batch's ordered keys for the one-line diagnostic.
fn keys(batch: &Value) -> impl Iterator<Item = &str> {
    batch["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Keep stdout machine-readable while exposing the dry plan in the service log.
pub(super) fn log(row: &Value) {
    let proposed: Vec<_> = row["would_start"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(keys)
        .collect();
    let refused = &row["first_refused"];
    if proposed.is_empty() && refused.is_null() {
        return;
    }
    let key_list = if proposed.is_empty() {
        "none".into()
    } else {
        proposed.join(", ")
    };
    let host = row["host"].as_str().unwrap_or("unknown");
    let mut line = format!(
        "would start {} keys: {key_list}; host={host} leg={WRITER_LEG}",
        proposed.len()
    );
    if let Some(reason) = refused["reason"].as_str() {
        use std::fmt::Write as _;
        let refused_keys = keys(refused).collect::<Vec<_>>().join(", ");
        let _ = write!(line, "; first refused {refused_keys}: {reason}");
    }
    eprintln!("{}", line.replace(['\r', '\n'], " "));
}
