//! Match native launch scope against durable run ownership, including remote receipts.
use crate::errors::{RefusalKind, ToolError};
use pg_spawnd::{lane_guard, record_file};
use pg_worker_core::{
    lockfile::{lock_with_retry, LockGuard},
    run::{record::run_dir, record_io::ensure_private_dir, review_signal::is_origin_copy},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::Path,
    time::{Duration, Instant},
};

/// Serialize overlapping Rust submissions from this state directory through acknowledgement.
pub(crate) fn reserve(
    state: &Path,
    card: &Value,
    keys: &[String],
) -> Result<Vec<LockGuard>, ToolError> {
    let scopes: BTreeSet<_> = keys
        .iter()
        .map(String::as_str)
        .chain(card["push_ref"].as_str())
        .map(|scope| Sha256::digest(scope)[0])
        .collect();
    if scopes.is_empty() {
        return Ok(Vec::new());
    }
    let directory = state.join("native-batch-locks");
    let error = |reason| ToolError::Internal(format!("native batch admission lock: {reason}"));
    ensure_private_dir(&directory).map_err(|err| error(err.to_string()))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    scopes
        .into_iter()
        .map(|scope| {
            lock_with_retry(
                &directory.join(format!("{scope:02x}.lock")),
                deadline.saturating_duration_since(Instant::now()),
                &mut rand::rng(),
            )
            .map_err(|err| error(err.to_string()))
        })
        .collect()
}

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
