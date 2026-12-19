//! Require the configured host-sync release while preserving Keeper's close transaction.
use super::{Object, Python, Result};
use serde_json::Value;
use std::collections::BTreeSet;

/// Apply the release gate only while the native automatic close evaluates this page.
pub(super) fn with_gate<'py, T>(
    py: &'py Python,
    store: &Object<'py>,
    call: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if std::env::var_os("PG_LANDING_HOSTS").is_none_or(|path| path.is_empty()) {
        return call();
    }
    let live = store.attr("_live_status")?;
    let record = store.attr("_record_evidence")?;
    let release_gate = py.release_gate(store, &live)?;
    let release_record = py.release_record(store, &record)?;
    store.set("_live_status", &release_gate)?;
    if let Err(error) = store.set("_record_evidence", &release_record) {
        store.delete("_live_status")?;
        return Err(error);
    }
    let result = call();
    store.delete("_record_evidence")?;
    store.delete("_live_status")?;
    result
}

/// Require a verified release on the read side; the write side reads the verified row just stored.
pub(super) fn requires_receipt(
    item: &Value,
    merge_project: &Value,
    release_project: &Value,
) -> bool {
    item["state"] == "open"
        && merge_project.is_string()
        && merge_project == release_project
        && item.get("_live_floor").is_none()
}

/// Match a verified receipt from this item epoch for precisely the same set of landings.
pub(super) fn already_recorded(rows: &[Value], item: &Value, offered: &Value) -> bool {
    let landings = |row: &Value| -> Option<BTreeSet<String>> {
        row["landings"]
            .as_array()?
            .iter()
            .map(|sha| sha.as_str().map(str::to_owned))
            .collect()
    };
    let Some(wanted) = landings(offered).filter(|keys| !keys.is_empty()) else {
        return false;
    };
    rows.iter().any(|row| {
        row["kind"] == "deploy"
            && row["verified"] == true
            && row["epoch"] == item["epoch"]
            && row["ref"]["source"] == "host-sync"
            && landings(&row["ref"]).is_some_and(|previous| previous == wanted)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn host_sync_close_gates_open_items_and_reuses_the_verified_landing_receipt() {
        let mut item = json!({"state": "open", "epoch": 1, "done_criteria": "Live: check"});
        let project = json!("demo");
        assert!(requires_receipt(&item, &project, &project));
        assert!(!requires_receipt(&item, &project, &json!("other")));
        item["_live_floor"] = json!(123);
        assert!(!requires_receipt(&item, &project, &project));
        let offer = json!({"source":"host-sync","landings":["a", "b"]});
        assert!(!already_recorded(&[], &item, &offer));
        let saved = json!({"verified":true,"kind":"deploy","epoch":1,
            "ref":{"source":"host-sync","landings":["b", "a"], "id":"host-sync:older"}});
        assert!(already_recorded(
            std::slice::from_ref(&saved),
            &item,
            &offer
        ));
        assert!(!already_recorded(
            &[saved],
            &item,
            &json!({"landings":["c"]})
        ));
    }
}
