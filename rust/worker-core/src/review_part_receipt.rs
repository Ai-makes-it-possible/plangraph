use super::matrix::family_parts;
use super::required_review_leg;
use super::{validate_review_join, PartVote, ReviewManifest, SeatVerdict};
use crate::review_finding::{answer_decision, listed_path, seat_decision};
use crate::review_split::{self, ReviewPart, CODEX_REVIEW_MODEL};
use crate::review_text::{record_answer, AnswerDecision};
use serde::Deserialize;
use serde_json::Value;

/// Keep the full manifest and witnessed seat identities alongside succinct verdict evidence.
pub fn compact_receipt(group: &Value) -> Value {
    let manifest = ReviewManifest::deserialize(&group["manifest"]).ok();
    let scoped = |path: &str| manifest.as_ref().is_some_and(|m| listed_path(m, path));
    let seats: Vec<_> = group["seats"].as_array().into_iter().flatten().map(|seat| {
        let text = record_answer(seat).unwrap_or_default();
        let answer_verdict = match answer_decision(seat, &text, &scoped) {
            Some(AnswerDecision::Review(verdict)) => verdict.as_str(),
            // Preserve the original apparent pass so the stored guard still explains the FAIL.
            Some(AnswerDecision::GuardFailure) => "PASS",
            None => "NOREVIEW",
        };
        let mut compact = serde_json::json!({
            "run_id": seat["run_id"], "head_sha": seat["head_sha"], "host":seat["host"],
            "role": seat["role"], "status":seat["status"], "exit_code":seat["exit_code"],
            "generation":seat["generation"], "checked_review_repository":seat["checked_review_repository"],
            "checked_review_result":seat["checked_review_result"],
            "verdict": seat["verdict"],
            "review_group":seat["review_group"], "chosen_leg":seat["chosen_leg"],
            "served_family":seat["served_family"], "served_model":seat["served_model"],
            "served_model_mismatch":seat["served_model_mismatch"],
            "witness_kind":seat["witness_kind"], "review_replay_digest":seat["review_replay_digest"],
            "item_key":seat["item_key"], "started":seat["started"], "ended":seat["ended"],
            "stdout_tail":format!("HEAD: {}\nFILES READ: {}\nTEST-GAMING: {}\nVERDICT: {}\n",
                review_split::parse_head_line_text(&text).unwrap_or_default(),
                review_split::files_read_text(&text).as_deref().unwrap_or("none"),
                review_split::parse_test_gaming_text(&text).as_str(),
                answer_verdict),
        });
        if seat["witness_kind"] == "codex_session" {
            compact["job_id"] = seat["job_id"].clone();
            compact["card_hash"] = seat["card_hash"].clone();
            compact["codex_session_witness"] = seat["codex_session_witness"].clone();
            compact["attempts"] = Value::Array(seat["attempts"].as_array().into_iter().flatten()
                .map(|attempt| serde_json::json!({"status":attempt["status"], "leg":attempt["leg"],
                    "codex_session_witness":attempt["codex_session_witness"]}))
                .collect());
        }
        compact
    }).collect();
    let mut receipt = serde_json::json!({
        "seat_group":group["seat_group"], "manifest":group["manifest"], "manifest_digest":group["manifest_digest"],
        "receipt_run_id":group["receipt_run_id"], "seats":seats, "reused":group["reused"],
        "reuse_manifest":group["reuse_manifest"],
    });
    for field in [
        "status",
        "passed",
        "reason",
        "verdict",
        "spare_refusals",
        "part_credit_history",
        "part_credit_gap",
    ] {
        if let Some(value) = group.get(field) {
            receipt[field] = value.clone();
        }
    }
    if let Some(pair) = group.get("required_review_pair") {
        receipt["required_review_pair"] = pair.clone();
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

/// Verify the session proof travels with the same job, final attempt and scope.
pub(super) fn codex_session_witnessed(record: &Value) -> bool {
    let proof = &record["codex_session_witness"];
    let Some(attempts) = record["attempts"].as_array() else {
        return false;
    };
    let Some(attempt) = attempts.last() else {
        return false;
    };
    record["chosen_leg"]["harness"] == "codex"
        && record["witness_kind"] == "codex_session"
        && record["served_model"] == CODEX_REVIEW_MODEL
        && record["served_model_mismatch"] != true
        && record["served_family"] == "openai"
        && proof["model"] == CODEX_REVIEW_MODEL
        && proof["session"]
            .as_str()
            .is_some_and(|session| !session.is_empty())
        && proof["job_id"].is_string()
        && proof["job_id"] == record["job_id"]
        && proof["head"].is_string()
        && proof["head"] == record["head_sha"]
        && proof["card_hash"].is_string()
        && proof["card_hash"] == record["card_hash"]
        && proof["scope"].is_object()
        && proof["scope"] == record["review_group"]
        && proof["attempt"] == attempts.len()
        && attempt["status"] == "completed"
        && attempt["leg"] == record["chosen_leg"]
        && attempt["codex_session_witness"] == *proof
}

/// Decode shared provenance or a legacy per-seat manifest and compute its digest.
pub(super) fn prior_manifest(value: &Value) -> Result<Option<(ReviewManifest, String)>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let manifest = ReviewManifest::deserialize(value)
        .map_err(|_| "split review prior manifest is malformed")?;
    let digest = manifest.digest();
    Ok(Some((manifest, digest)))
}

/// Validate a reused seat and locate the scope its original witness covers today.
pub(super) fn reused_index(
    current: &ReviewManifest,
    vote: &PartVote<'_>,
    proof: &Value,
    shared: Option<&(ReviewManifest, String)>,
) -> Result<usize, String> {
    let legacy;
    let (prior, digest) = if let Some(shared) = shared {
        shared
    } else {
        legacy =
            prior_manifest(&proof["manifest"])?.ok_or("split review prior manifest is missing")?;
        &legacy
    };
    let index = proof["index"]
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| index.checked_sub(1))
        .ok_or("invalid reused part index")?;
    let old = prior.parts.get(vote.index).ok_or("missing original part")?;
    let new = current.parts.get(index).ok_or("missing destination part")?;
    if prior.head != vote.head
        || digest != vote.manifest_digest
        || old.digest != vote.patch_digest
        || vote.verdict != SeatVerdict::Pass
        || !reusable(prior, old, current, new)
    {
        return Err("split review reuse differs in patch, callers or criteria".into());
    }
    Ok(index)
}

/// Find compatible witnesses. The caller carries the prior manifest once for the whole join.
pub fn reusable_part_receipts(current: &ReviewManifest, prior: &Value) -> Vec<Value> {
    let Ok(previous) = serde_json::from_value::<ReviewManifest>(prior["manifest"].clone()) else {
        return Vec::new();
    };
    if current.base != previous.base
        || current.criteria_digest.is_empty()
        || current.criteria_digest != previous.criteria_digest
    {
        return Vec::new();
    }
    let digest = previous.digest();
    let scoped = |path: &str| listed_path(&previous, path);
    let mut decided = Vec::new();
    for record in prior["seats"].as_array().into_iter().flatten() {
        if record["review_group"]["manifest_digest"] != digest {
            continue;
        }
        let text = record_answer(record).unwrap_or_default();
        let Some(decision) = seat_decision(record, &text, &scoped) else {
            continue;
        };
        let Some(index) = record["review_group"]["index"]
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| index.checked_sub(1))
        else {
            continue;
        };
        let family = record["chosen_leg"]["id"]
            .as_str()
            .and_then(required_review_leg)
            .map_or_else(|| record["served_family"].as_str(), |leg| Some(leg.family));
        decided.push((record, (family, index), decision));
    }
    // A family that dissented on a part carries no pass for it into a later round.
    let results = family_parts(
        decided
            .iter()
            .map(|(_, part, decision)| (*part, decision.verdict())),
    );
    let mut reused = Vec::new();
    for (record, part, decision) in decided {
        if decision != AnswerDecision::Review(SeatVerdict::Pass)
            || results.get(&part) != Some(&SeatVerdict::Pass)
        {
            continue;
        }
        let Some(older) = previous.parts.get(part.1) else {
            continue;
        };
        if older.hunks.is_empty() || older.dependency_digest.is_empty() {
            continue;
        }
        if let Some(index) = current
            .parts
            .iter()
            .position(|part| reusable(&previous, older, current, part))
        {
            reused.push(
                serde_json::json!({"run_id":record["run_id"],"index":index+1,
                "record":record}),
            );
        }
    }
    reused
}

/// Reuse only full patch evidence whose paths, bytes, criteria, and dependencies still match.
pub fn reusable(
    old_manifest: &ReviewManifest,
    old: &ReviewPart,
    new_manifest: &ReviewManifest,
    new: &ReviewPart,
) -> bool {
    old_manifest.base == new_manifest.base
        && !new_manifest.criteria_digest.is_empty()
        && old_manifest.criteria_digest == new_manifest.criteria_digest
        && !old.hunks.is_empty()
        && !new.hunks.is_empty()
        && old.paths == new.paths
        && old.digest == new.digest
        && !new.dependency_digest.is_empty()
        && old.dependency_digest == new.dependency_digest
}

#[cfg(test)]
mod checked_history_tests {
    use super::*;

    /// Keep scoped result identifiers and the durable history locator in compact projections.
    #[test]
    fn compact_checked_history_keeps_generation_and_scope() {
        let reference =
            serde_json::json!({"version":1,"attempt":1,"artifact_digest":"a".repeat(64)});
        let history = serde_json::json!({"version":1,"locator":"full.json"});
        let gap = serde_json::json!({"kind":"item_review_unresolved","items":["demo:ONE"]});
        let group = serde_json::json!({"seats":[{"generation":9,"checked_review_repository":"demo",
            "checked_review_result":reference}],"part_credit_history":history,"part_credit_gap":gap});
        let compact = compact_receipt(&group);
        assert_eq!(compact["seats"][0]["generation"], 9);
        assert_eq!(compact["seats"][0]["checked_review_repository"], "demo");
        assert_eq!(compact["seats"][0]["checked_review_result"], reference);
        assert_eq!(compact["part_credit_history"], history);
        assert_eq!(compact["part_credit_gap"], gap);
    }
}
