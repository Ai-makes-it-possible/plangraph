//! Verify the artifact and witness sealed by a supervised review attempt.
use super::{
    record_file::{open_record, MAX_RECORD_BYTES},
    review_signal::is_origin_copy,
};
use crate::{
    lane_delete::valid_sha,
    review_split::{key_tail, normalize_head_tail, unquoted_lines, SeatVerdict},
    review_text::{classify_answer, AnswerDecision},
};
use serde_json::{json, Value};
use std::{io::Read, path::Path};

pub use crate::review_split::digest as sha256;
pub const REPOSITORY: &str = "checked_review_repository";
pub const REFERENCE: &str = "checked_review_result";

/// Bind either the measured split part or the fully verified CLI comparison.
pub fn scope(record: &Value) -> Option<(&str, &str, &str, &Value)> {
    let part = &record["review_group"];
    let diff = &record["review_binding"];
    let (base, head, digest) = if part.is_null() {
        (
            diff["base_sha"].as_str()?,
            diff["head_sha"].as_str()?,
            diff["diff_sha256"].as_str()?,
        )
    } else {
        part["seat_group"]
            .as_str()
            .filter(|group| !group.is_empty())?;
        let total = part["total"].as_u64()?;
        part["index"]
            .as_u64()
            .filter(|index| (1..=total).contains(index))?;
        part["manifest_digest"]
            .as_str()
            .filter(|value| valid_digest(value))?;
        (
            part["base"].as_str()?,
            part["head"].as_str()?,
            part["patch_digest"].as_str()?,
        )
    };
    (valid_sha(base)
        && valid_sha(head)
        && base != head
        && valid_digest(digest)
        && record["head_sha"] == head)
        .then_some((base, head, digest, part))
}

/// Check the size and encoding of a SHA-256 digest.
fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Use only the final attempt's verified serving witness.
pub fn serving_witness(attempt: &Value) -> Option<Value> {
    let kind = attempt["witness_kind"].as_str()?;
    let model = attempt["served_model"].as_str()?;
    let family = attempt["served_family"].as_str()?;
    let finish = attempt["finish_reason"].as_str()?;
    (attempt["status"] == "completed"
        && matches!(
            kind,
            "cli_reported" | "response-side-gateway-call-log" | "native_harness"
        )
        && [model, family]
            .into_iter()
            .all(crate::review_text::known_identity)
        && matches!(finish, "stop" | "end_turn"))
    .then(|| json!({"kind":kind,"model":model,"family":family,"finish_reason":finish}))
}

/// Validate the same exact answer and one canonical HEAD field both at seal and load.
pub fn verified_answer(record: &Value, answer: &str, head: &str) -> Option<SeatVerdict> {
    let mut heads = unquoted_lines(answer).filter_map(|line| key_tail(line, "HEAD"));
    if heads.next().map(normalize_head_tail) != Some(head) || heads.next().is_some() {
        return None;
    }
    match classify_answer(record, answer)? {
        AnswerDecision::Review(verdict) => Some(verdict),
        AnswerDecision::GuardFailure => None,
    }
}

/// Read an existing sealed artifact within the run record size limit.
pub fn sealed_bytes(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    let mut bytes = Vec::new();
    open_record(path)?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(std::io::Error::other("checked result too large"));
    }
    Ok(bytes)
}

/// Recheck the exact terminal attempt and both digests of the owner's sealed artifact.
pub fn load(
    record: &Value,
    index: u64,
    read: impl FnOnce(u64) -> Option<Vec<u8>>,
) -> Result<(Value, Vec<u8>), &'static str> {
    let refused = "checked result evidence is absent or invalid";
    let (base, head, diff, part) = scope(record).ok_or(refused)?;
    let run = record["run_id"].as_str().ok_or(refused)?;
    let active = record["attempts"]
        .as_array()
        .filter(|rows| rows.len() as u64 == index)
        .and_then(|rows| rows.last())
        .ok_or(refused)?;
    let witness = serving_witness(active).ok_or(refused)?;
    let reference = &record[REFERENCE];
    if record["role"] != "review"
        || record["status"] != "completed"
        || record["exit_code"] != 0
        || !record["survivors"].is_null()
        || is_origin_copy(record)
        || !record["review_binding_error"].is_null()
        || (part.is_null() && record["completion"]["review_binding"] != record["review_binding"])
        || reference["version"] != 1
        || reference["attempt"] != index
    {
        return Err(refused);
    }
    let bytes = read(index).ok_or(refused)?;
    if reference["artifact_digest"] != sha256(&bytes) {
        return Err(refused);
    }
    let result: Value = serde_json::from_slice(&bytes).map_err(|_| refused)?;
    let answer = result["answer"].as_str().ok_or(refused)?;
    let expected_items: std::collections::BTreeSet<_> = record["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&record["item_key"]))
        .filter_map(Value::as_str)
        .collect();
    if result["version"] != 1
        || result["run_id"] != run
        || result["owner"] != record["host"]
        || result["generation"] != record["generation"]
        || result["attempt"] != index
        || result["repository"] != record[REPOSITORY]
        || result["item_keys"] != json!(expected_items)
        || result["base"] != base
        || result["head"] != head
        || result["diff_digest"] != diff
        || &result["part"] != part
        || result["witness"] != witness
        || result["answer_digest"] != reference["answer_digest"]
        || result["answer_digest"] != sha256(answer.as_bytes())
        || result["answer_bytes"] != reference["answer_bytes"]
        || result["answer_bytes"] != answer.len()
    {
        return Err(refused);
    }
    let verdict = verified_answer(record, answer, head).ok_or(refused)?;
    if result["verdict"] != verdict.as_str() {
        return Err(refused);
    }
    Ok((result, bytes))
}
