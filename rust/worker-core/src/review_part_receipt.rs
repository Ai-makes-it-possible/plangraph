use super::{validate_review_join, SeatVerdict};
use crate::review_split;
use serde_json::Value;

/// Keep the full manifest and witnessed seat identities alongside succinct verdict evidence.
pub fn compact_receipt(group: &Value) -> Value {
    let seats: Vec<_> = group["seats"].as_array().into_iter().flatten().map(|seat| {
        let text = crate::review_text::record_answer(seat).unwrap_or_default();
        let evidence = serde_json::json!({
            "files_read": review_split::files_read_text(&text),
            "verdict": crate::review_text::answer_verdict(seat, &text).map(SeatVerdict::as_str),
        });
        serde_json::json!({
            "run_id": seat["run_id"], "head_sha": seat["head_sha"], "host":seat["host"],
            "role": seat["role"], "status":seat["status"], "exit_code":seat["exit_code"],
            "verdict": seat["verdict"],
            "review_group":seat["review_group"], "chosen_leg":seat["chosen_leg"],
            "served_family":seat["served_family"], "served_model":seat["served_model"],
            "served_model_mismatch":seat["served_model_mismatch"],
            "witness_kind":seat["witness_kind"], "review_replay_digest":seat["review_replay_digest"],
            "item_key":seat["item_key"], "started":seat["started"], "ended":seat["ended"],
            "stdout_tail":format!("HEAD: {}\nFILES READ: {}\nTEST-GAMING: {}\nVERDICT: {}\n",
                review_split::parse_head_line_text(&text).unwrap_or_default(),
                evidence["files_read"].as_str().unwrap_or("none"),
                review_split::parse_test_gaming_text(&text).as_str(),
                evidence["verdict"].as_str().unwrap_or("PENDING")),
        })
    }).collect();
    let mut receipt = serde_json::json!({
        "seat_group":group["seat_group"], "manifest":group["manifest"], "manifest_digest":group["manifest_digest"],
        "receipt_run_id":group["receipt_run_id"], "seats":seats, "reused":group["reused"],
        "reuse_manifest":group["reuse_manifest"],
    });
    for field in ["status", "passed", "reason", "verdict", "spare_refusals"] {
        if let Some(value) = group.get(field) {
            receipt[field] = value.clone();
        }
    }
    receipt
}
/// Persist an exact-head acceptance after verifying reviewer independence from the writers.
pub fn publish_review_join(
    state: &std::path::Path,
    group: &Value,
    head: &str,
    writers: &[String],
) -> Result<(), String> {
    if validate_review_join(group, head, writers)? != SeatVerdict::Pass {
        return Err("split review lacks independent acceptance".into());
    }
    let path = receipt_path(state, head)?;
    let bytes = serde_json::to_vec(&compact_receipt(group)).map_err(|error| error.to_string())?;
    crate::run::record_io::atomic_write_private(&path, &bytes).map_err(|error| error.to_string())
}

/// Reload, but never implicitly approve, the compact receipt for a reviewed head.
pub fn read_review_join(state: &std::path::Path, head: &str) -> Result<Option<Value>, String> {
    let path = receipt_path(state, head)?;
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Save immutable evidence from a fix round even when one part requested changes.
pub fn save_review_history(
    state: &std::path::Path,
    group: &Value,
    head: &str,
) -> Result<(), String> {
    let path = receipt_path(state, head)?.with_extension("history.json");
    let bytes = serde_json::to_vec(&compact_receipt(group)).map_err(|error| error.to_string())?;
    crate::run::record_io::atomic_write_private(&path, &bytes).map_err(|error| error.to_string())
}

/// Read earlier scoped witnesses for comparison with the new manifest.
pub fn read_review_history(state: &std::path::Path, head: &str) -> Result<Option<Value>, String> {
    let path = receipt_path(state, head)?.with_extension("history.json");
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn receipt_path(state: &std::path::Path, head: &str) -> Result<std::path::PathBuf, String> {
    if !crate::lane_delete::valid_sha(head) {
        return Err("invalid split review head".into());
    }
    Ok(state
        .join("review-parts")
        .join(format!("joined-{head}.json")))
}
