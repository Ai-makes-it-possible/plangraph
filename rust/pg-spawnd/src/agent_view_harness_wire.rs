//! Validate and mask the allowlisted fields crossing the inventory boundary.
use pg_worker_core::resource_history::harness::{project, MAX_RECORDS};
use serde_json::{json, Value};

/// Forward only the sanitized wire fields from a remote or previously collected host.
pub(crate) fn transfer(to: &mut Value, from: &Value) {
    let source = &from["harness_sessions"];
    if let Some(rows) = source["records"].as_array() {
        let records: Vec<_> = rows.iter().take(MAX_RECORDS).filter_map(project).collect();
        to["harness_sessions"] = json!({
            "complete": source["complete"] == true && records.len() == rows.len(),
            "records": records,
            "skipped_lines": source["skipped_lines"].as_u64().unwrap_or_default()
        });
    } else if let Some(reason @ ("missing" | "denied" | "invalid" | "timeout" | "unreadable")) =
        source["reason"].as_str()
    {
        to["harness_sessions"] = json!({"reason":reason,"complete":false});
    }
}

/// Suppress private values without altering the numeric measurements or stable digest.
pub(crate) fn mask(
    host: &mut Value,
    mask_text: &impl Fn(&str) -> String,
    mask_item: &impl Fn(&str) -> String,
) {
    let Some(rows) = host
        .get_mut("harness_sessions")
        .and_then(|source| source.get_mut("records"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for row in rows {
        for (key, mask) in [
            ("branch", mask_text as &dyn Fn(&str) -> String),
            ("model", mask_text),
            ("item", mask_item),
        ] {
            if row[key].as_str().is_some_and(|text| mask(text) != text) {
                row[key] = Value::Null;
            }
        }
    }
}
