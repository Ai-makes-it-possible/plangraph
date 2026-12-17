use super::SeatVerdict;
use crate::review_split;
use serde_json::Value;

/// Keep the full manifest and witnessed seat identities alongside succinct verdict evidence.
pub fn compact_receipt(group: &Value) -> Value {
    let seats: Vec<_> = group["seats"].as_array().into_iter().flatten().map(|seat| {
        let text = crate::review_text::record_answer(seat).unwrap_or_default();
        let evidence = serde_json::json!({
            "files_read": review_split::files_read_text(&text),
            "verdict": review_split::parse_verdict_text(&text).map(SeatVerdict::as_str),
        });
        serde_json::json!({
            "run_id": seat["run_id"], "head_sha": seat["head_sha"], "host":seat["host"],
            "role": seat["role"], "status":seat["status"], "exit_code":seat["exit_code"],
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
    for field in ["status", "passed", "reason", "verdict"] {
        if let Some(value) = group.get(field) {
            receipt[field] = value.clone();
        }
    }
    receipt
}
