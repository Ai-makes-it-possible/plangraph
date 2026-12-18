//! Match native launch scope against durable run ownership, including remote receipts.
use crate::errors::{RefusalKind, ToolError};
use pg_spawnd::{lane_guard, record_file};
use pg_worker_core::run::{record::run_dir, review_signal::is_origin_copy};
use serde_json::Value;
use std::path::Path;

/// Check run scope before placement and again while the target registers the run.
pub(crate) fn check(state: &Path, card: &Value, keys: &[String]) -> Result<(), ToolError> {
    check_scope(state, card, keys).map_err(|refusal| ToolError::Refused {
        kind: RefusalKind::Lane(refusal.code),
        message: refusal.message,
        legs: vec![],
    })
}

/// Check the reconciled run scope with the same refusal type as local lane admission.
pub(crate) fn check_scope(
    state: &Path,
    card: &Value,
    keys: &[String],
) -> Result<(), lane_guard::Refusal> {
    let wanted_ref = card["push_ref"].as_str();
    if wanted_ref.is_none() && keys.is_empty() {
        return Ok(());
    }
    for row in crate::records::list_runs(state) {
        if row["run_kind"] != "native-codex"
            || !matches!(row["role"].as_str(), None | Some("implement" | "writer" | "fix"))
            || pg_worker_core::run_finished(&row).unwrap_or(false)
            // The origin hands off its released queue row before the target registers.
            || (row["status"] == "queued" && row["origin_receipt"] == true && row["overflow_remote"] != true)
        {
            continue;
        }
        let Some(id) = row["run_id"].as_str() else {
            continue;
        };
        let Ok(directory) = run_dir(state, id) else {
            continue;
        };
        let held_keys = lane_guard::record_keys(&row);
        if keys.iter().any(|key| held_keys.contains(key))
            || wanted_ref.is_some_and(|reference| holds_ref(&row, &directory, reference))
        {
            return Err(lane_guard::Refusal {
                code: "duplicate_batch",
                message: format!("duplicate_batch: {id}"),
            });
        }
    }
    Ok(())
}

/// Older local writers stored their proposed push ref only in the private launch request.
fn holds_ref(record: &Value, directory: &Path, reference: &str) -> bool {
    record["push_ref"] == reference
        || record["pushed"] == reference
        || (record["push_ref"].is_null()
            && !is_origin_copy(record)
            && record_file::read_json(&directory.join("native-request.json")).is_ok_and(
                |request| {
                    request["record"]["run_id"] == record["run_id"]
                        && request["card"]["push_ref"] == reference
                },
            ))
}

/// Check a placement request which carries the card but no brief.
pub(crate) fn check_card(state: &Path, card: &Value) -> Result<(), ToolError> {
    let extra = crate::lane_admit::card_keys(card, std::env::var("PLANGRAPH_SPAWN_ITEM").ok());
    let keys = lane_guard::launch_keys("", &extra).map_err(crate::placement::parameter)?;
    check(state, card, &keys)
}
