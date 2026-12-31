//! Validate and mask the allowlisted fields crossing the inventory boundary.
use pg_worker_core::resource_history::harness::{Page, SOURCE};
use serde_json::Value;

/// Admit only the bounded, validated page received from a remote host.
pub(crate) fn transfer(to: &mut Value, from: &Value) {
    if let Some(page) = Page::read(&from[SOURCE]) {
        to[SOURCE] = serde_json::to_value(page).expect("session pages serialize");
    }
}

/// Suppress private values without altering the numeric measurements or stable digest.
pub(crate) fn mask(
    host: &mut Value,
    mask_text: &impl Fn(&str) -> String,
    mask_item: &impl Fn(&str) -> String,
) {
    let Some(rows) = host
        .get_mut(SOURCE)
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
