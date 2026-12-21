//! Validate a complete split-review generation before authorizing replay.
use super::{digest, valid_digest, Request};
use pg_worker_core::{
    review_split::{compatible_reused_part, ReviewManifest, REQUIRED_LEGS},
    review_text::known_identity,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, io};

/// Prove that this generation binds the original range, checked roster and per-item requests.
pub(super) fn matches(proof: &Value, requests: &[Request]) -> io::Result<bool> {
    let membership = &proof["membership"];
    let manifest: ReviewManifest = serde_json::from_value(proof["manifest"].clone())?;
    let manifest_digest = manifest.digest();
    let Some(roster) = proof["roster"]
        .as_array()
        .filter(|roster| !roster.is_empty())
    else {
        return Ok(false);
    };
    let Some(results) = proof["checked_results"]
        .as_array()
        .filter(|rows| rows.len() == roster.len())
    else {
        return Ok(false);
    };
    let roster_digest = digest(&serde_json::to_vec(roster)?);
    let membership_digest = digest(&serde_json::to_vec(membership)?);
    let identity = digest(&serde_json::to_vec(&json!([
        membership["repository"],
        manifest.base,
        manifest.head,
        manifest_digest,
        roster_digest,
    ]))?);
    if proof["key"] != identity
        || membership["version"] != 1
        || membership["base"] != manifest.base
        || membership["head"] != manifest.head
        || membership["manifest_digest"] != manifest_digest
        || !membership["repository"]
            .as_str()
            .is_some_and(|repository| !repository.trim().is_empty())
        || !membership["paths"].is_object()
        || !membership["bindings"].is_object()
    {
        return Ok(false);
    }
    let prior: Option<ReviewManifest> = serde_json::from_value(proof["reuse_manifest"].clone())?;
    let mut sources = BTreeMap::new();
    let mut slots = std::collections::BTreeSet::new();
    for (row, result) in roster.iter().zip(results) {
        let Some(index) = row["index"]
            .as_u64()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| usize::try_from(i).ok())
        else {
            return Ok(false);
        };
        let Some(part) = manifest.parts.get(index) else {
            return Ok(false);
        };
        let Some(run) = row["run_id"].as_str() else {
            return Ok(false);
        };
        let record_digest = digest(&serde_json::to_vec(result)?);
        let scope = &result["part"];
        let delivery_digest = digest(&serde_json::to_vec(&json!([
            scope["manifest_digest"],
            scope["index"],
            scope["patch_digest"],
            scope["seat_group"],
            run,
            result["attempt"],
            record_digest
        ]))?);
        let prior_matches = result["head"] == manifest.head
            || prior.as_ref().is_some_and(|prior| {
                scope["manifest_digest"] == prior.digest()
                    && result["head"] == prior.head
                    && scope["index"]
                        .as_u64()
                        .and_then(|index| index.checked_sub(1))
                        .and_then(|index| usize::try_from(index).ok())
                        .and_then(|index| prior.parts.get(index))
                        .is_some_and(|older| compatible_reused_part(prior, older, &manifest, part))
            });
        let witness = &result["witness"];
        let family_matches = row["family"]
            .as_str()
            .and_then(|family| REQUIRED_LEGS.iter().find(|leg| leg.family == family))
            .is_some_and(|leg| {
                witness["family"]
                    .as_str()
                    .is_some_and(|family| leg.matches_family(family))
            });
        let referenced_head = result["answer"]
            .as_str()
            .and_then(pg_worker_core::review_split::parse_head_line_text);
        if !prior_matches
            || !family_matches
            || !witness["model"].as_str().is_some_and(known_identity)
            || !matches!(
                witness["kind"].as_str(),
                Some("cli_reported" | "native_harness" | "response-side-gateway-call-log")
            )
            || !matches!(witness["finish_reason"].as_str(), Some("stop" | "end_turn"))
            || !matches!(
                result["verdict"].as_str(),
                Some("PASS" | "REQUEST_CHANGES" | "FAIL")
            )
            || result["head"].as_str() != referenced_head.as_deref()
            || !slots.insert((row["family"].as_str(), index))
            || result["version"] != 1
            || result["run_id"] != run
            || result["attempt"] != row["attempt_id"]
            || result["base"] != membership["base"]
            || result["repository"] != membership["repository"]
            || row["record_digest"] != record_digest
            || row["delivery_digest"] != delivery_digest
            || scope["patch_digest"] != part.digest
            || scope["paths"] != json!(part.paths)
            || (result["head"] == manifest.head
                && (scope["manifest_digest"] != manifest_digest || scope["index"] != row["index"]))
            || !scope["manifest_digest"].as_str().is_some_and(valid_digest)
            || !result["answer"].as_str().is_some_and(|answer| {
                result["answer_digest"] == digest(answer.as_bytes())
                    && result["answer_bytes"] == answer.len()
            })
            || sources.insert(run, row).is_some()
        {
            return Ok(false);
        }
    }
    Ok(requests.iter().all(|request| {
        let original = &membership["bindings"][&request.key];
        request.head == manifest.head
            && request.manifest_digest == manifest_digest
            && request.membership_digest == membership_digest
            && request.roster_digest == roster_digest
            && original["head"] == request.head
            && original["key"] == request.key
            && original["epoch"] == request.epoch
            && original["round"] == request.round
            && request.families.iter().all(|family| {
                family.source_proofs.iter().all(|source| {
                    sources.get(source.run_id.as_str()).is_some_and(|row| {
                        row["family"] == family.family
                            && row["attempt_id"] == source.attempt_id
                            && row["record_digest"] == source.record_digest
                            && row["delivery_digest"] == source.delivery_digest
                    })
                })
            })
    }))
}
