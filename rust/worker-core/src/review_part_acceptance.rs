//! Require independently served verdicts for every pinned manifest scope.
use super::{ReviewManifest, SeatVerdict};
use crate::run::record::valid_run_id;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One required-review candidate and its serving family and effort.
#[derive(Debug)]
pub struct ReviewSeat {
    pub id: &'static str,
    pub family: &'static str,
    pub effort: Option<&'static str>,
}

/// D-7340 review seat chain. Two distinct eligible families cover each scope.
pub const REQUIRED_LEGS: [ReviewSeat; 4] = [
    ReviewSeat {
        id: "opencode-go-muse-ember",
        family: "muse",
        effort: Some("max"),
    },
    ReviewSeat {
        id: "opencode-go-subq-savant",
        family: "subq",
        effort: Some("max"),
    },
    ReviewSeat {
        id: "opencode-go-deepseek-v4-flash",
        family: "deepseek",
        effort: None,
    },
    ReviewSeat {
        id: "claude-sonnet-5-5-high",
        family: "anthropic",
        effort: Some("high"),
    },
];

/// Number of independently served families required for one scope.
pub const REQUIRED_SEATS: usize = 2;

/// First two families of the chain, used by fixtures with all legs available.
pub const REQUIRED_PART_FAMILIES: [&str; REQUIRED_SEATS] =
    [REQUIRED_LEGS[0].family, REQUIRED_LEGS[1].family];

/// Resolve a review leg against the ordered chain.
pub fn required_review_leg(id: &str) -> Option<&'static ReviewSeat> {
    REQUIRED_LEGS.iter().find(|leg| leg.id == id)
}

impl ReviewSeat {
    /// Match both planner and keeper spellings of this serving family.
    pub fn matches_family(&self, family: &str) -> bool {
        self.family == family
            || matches!(
                (self.family, family),
                ("anthropic", "claude") | ("muse", "meta")
            )
    }
}

/// Scope identity for one witnessed seat in a joined review.
#[derive(Clone, Debug)]
pub struct PartVote<'a> {
    pub run: &'a str,
    pub head: &'a str,
    pub family: &'a str,
    pub manifest_digest: &'a str,
    pub patch_digest: &'a str,
    pub index: usize,
    pub verdict: SeatVerdict,
}

impl<'a> PartVote<'a> {
    /// Read bound scope from a run record after its completion witness is verified.
    pub fn from_record(record: &'a Value, family: &'a str, verdict: SeatVerdict) -> Option<Self> {
        let group = &record["review_group"];
        Some(Self {
            run: record["run_id"].as_str()?,
            head: group["head"].as_str()?,
            family,
            manifest_digest: group["manifest_digest"].as_str()?,
            patch_digest: group["patch_digest"].as_str()?,
            index: usize::try_from(group["index"].as_u64()?)
                .ok()?
                .checked_sub(1)?,
            verdict,
        })
    }
}

/// Evaluate exact family-by-part coverage, with one unique witnessed run per slot.
pub fn joined_part_verdict<'a>(
    manifest: &ReviewManifest,
    expected_head: &str,
    required: &[&str],
    votes: impl IntoIterator<Item = PartVote<'a>>,
) -> Result<SeatVerdict, String> {
    let families: BTreeSet<_> = required.iter().copied().collect();
    if families.len() != required.len() || families.len() < REQUIRED_SEATS {
        return Err("invalid split review range or required families".into());
    }
    join_votes(manifest, expected_head, families.len(), votes, |family| {
        families.contains(family)
    })
}

/// Require enough distinct eligible families on every individual scope.
fn join_votes<'a>(
    manifest: &ReviewManifest,
    expected_head: &str,
    required: usize,
    votes: impl IntoIterator<Item = PartVote<'a>>,
    eligible: impl Fn(&str) -> bool,
) -> Result<SeatVerdict, String> {
    if expected_head != manifest.head || manifest.parts.len() < 2 {
        return Err("invalid split review range or required families".into());
    }
    let digest = manifest.digest();
    let mut runs = BTreeSet::new();
    let mut matrix = BTreeMap::new();
    for vote in votes {
        if vote.head != manifest.head
            || vote.manifest_digest != digest
            || !eligible(vote.family)
            || !valid_run_id(vote.run)
            || !runs.insert(vote.run)
            || !manifest
                .parts
                .get(vote.index)
                .is_some_and(|part| part.digest == vote.patch_digest)
            || matrix
                .insert((vote.family, vote.index), vote.verdict)
                .is_some()
        {
            return Err("split review witness does not match a unique manifest slot".into());
        }
    }
    if matrix
        .values()
        .any(|verdict| *verdict == SeatVerdict::RequestChanges)
    {
        return Ok(SeatVerdict::RequestChanges);
    }
    let mut coverage = vec![0; manifest.parts.len()];
    for (_, index) in matrix.keys() {
        coverage[*index] += 1;
    }
    if coverage.iter().any(|&count| count < required) {
        return Ok(SeatVerdict::Pending);
    }
    if matrix.values().all(|verdict| *verdict == SeatVerdict::Pass) {
        Ok(SeatVerdict::Pass)
    } else {
        Ok(SeatVerdict::Fail)
    }
}

/// Verify a joined transport receipt using the actual terminal review records.
pub fn validate_review_join(
    group: &Value,
    head: &str,
    writers: &[String],
) -> Result<SeatVerdict, String> {
    validate_review_join_with_families(group, head, writers).map(|(verdict, _)| verdict)
}

/// Validate the join and return the serving families of its passing witnesses.
pub fn validate_review_join_with_families(
    group: &Value,
    head: &str,
    writers: &[String],
) -> Result<(SeatVerdict, BTreeSet<String>), String> {
    let manifest: ReviewManifest = serde_json::from_value(group["manifest"].clone())
        .map_err(|_| "split review manifest missing or malformed")?;
    if !manifest
        .parts
        .iter()
        .any(|part| part.name.as_deref() == Some("integration"))
    {
        return Err("split review manifest has no integration scope".into());
    }
    if group["manifest_digest"].as_str() != Some(&manifest.digest()) {
        return Err("split review manifest digest differs".into());
    }
    let records = group["seats"]
        .as_array()
        .ok_or("split review witnesses missing")?;
    let shared_prior = group
        .get("reuse_manifest")
        .filter(|value| !value.is_null())
        .map(|value| {
            let manifest = ReviewManifest::deserialize(value)
                .map_err(|_| "split review prior manifest is malformed")?;
            let digest = manifest.digest();
            Ok::<_, &str>((manifest, digest))
        })
        .transpose()?;
    let mut proofs = BTreeMap::new();
    for proof in group["reused"].as_array().into_iter().flatten() {
        if let Some(run) = proof["run_id"].as_str() {
            proofs.entry(run).or_insert(proof);
        }
    }
    let mut votes = Vec::new();
    let mut passing_families = BTreeSet::new();
    for record in records {
        if record["status"] != "completed" || record["exit_code"] != 0 || record["role"] != "review"
        {
            continue;
        }
        let text = crate::review_text::record_answer(record).unwrap_or_default();
        let Some(verdict) = super::parse_verdict_text(&text) else {
            continue;
        };
        let recorded = record["verdict"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase();
        // An execution guard can reject an apparent approval. Preserve explicit negative votes.
        if recorded == "no_verdict"
            || (verdict == SeatVerdict::Pass
                && matches!(recorded.as_str(), "fail" | "halt" | "request_changes"))
        {
            continue;
        }
        let family = record["served_family"]
            .as_str()
            .ok_or("split review has no serving family")?;
        let seen = record["head_sha"]
            .as_str()
            .ok_or("split review has no witnessed head")?;
        let leg = record["chosen_leg"]["id"]
            .as_str()
            .and_then(required_review_leg)
            .ok_or("split review serving leg is outside the required chain")?;
        let witnessed = record["witness_kind"] == "response-side-gateway-call-log"
            || (leg.family == "anthropic"
                && record["chosen_leg"]["harness"] == "claude"
                && record["witness_kind"] == "cli_reported"
                && record["served_model"].as_str().is_some_and(|model| {
                    model == "claude-sonnet-5-5" || model.starts_with("claude-sonnet-5-5-")
                }));
        if writers.iter().any(|writer| leg.matches_family(writer))
            || !leg.matches_family(family)
            || !record["chosen_leg"]["family"]
                .as_str()
                .is_some_and(|family| leg.matches_family(family))
            || record["served_model_mismatch"] == true
            || !record["served_model"]
                .as_str()
                .is_some_and(|model| !model.is_empty() && model != "unwitnessed")
            || !witnessed
        {
            return Err("split review serving witness is invalid".into());
        }
        if verdict == SeatVerdict::Pass
            && (!super::has_files_read(&text)
                || super::parse_head_line_text(&text).as_deref() != Some(seen)
                || super::parse_test_gaming_text(&text) != super::TestGaming::No)
        {
            return Err("split review accepted without exact-head review evidence".into());
        }
        let mut vote = PartVote::from_record(record, leg.family, verdict)
            .ok_or("split review scope binding missing")?;
        if vote.head != seen {
            return Err("split review scope and witness heads differ".into());
        }
        if seen != head {
            let proof = proofs
                .get(vote.run)
                .ok_or("split review is missing its prior witness provenance")?;
            // Older receipts embedded the prior manifest independently for each witness.
            let legacy;
            let (prior, prior_digest) = if let Some(shared) = &shared_prior {
                (&shared.0, shared.1.as_str())
            } else {
                let manifest = ReviewManifest::deserialize(&proof["manifest"])
                    .map_err(|_| "split review prior manifest is malformed")?;
                let digest = manifest.digest();
                legacy = (manifest, digest);
                (&legacy.0, legacy.1.as_str())
            };
            let current_index = proof["index"]
                .as_u64()
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| index.checked_sub(1))
                .ok_or("invalid reused part index")?;
            let old = prior.parts.get(vote.index).ok_or("missing original part")?;
            let new = manifest
                .parts
                .get(current_index)
                .ok_or("missing destination part")?;
            if prior.head != seen
                || prior_digest != vote.manifest_digest
                || old.digest != vote.patch_digest
                || verdict != SeatVerdict::Pass
                || !reusable(prior, old, &manifest, new)
            {
                return Err("split review reuse differs in patch, callers or criteria".into());
            }
            vote.head = head;
            vote.index = current_index;
            vote.manifest_digest = group["manifest_digest"]
                .as_str()
                .ok_or("split review digest missing")?;
        }
        if verdict == SeatVerdict::Pass {
            passing_families.insert(family.to_owned());
        }
        votes.push(vote);
    }
    let verdict = join_votes(&manifest, head, REQUIRED_SEATS, votes, |_| true)?;
    if verdict == SeatVerdict::Pass
        && records
            .iter()
            .any(|record| matches!(record["status"].as_str(), Some("queued" | "running")))
    {
        return Ok((SeatVerdict::Pending, passing_families));
    }
    Ok((verdict, passing_families))
}

#[path = "review_part_receipt.rs"]
mod receipt;
pub use receipt::{
    compact_receipt, publish_review_join, read_review_history, read_review_join,
    save_review_history,
};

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
    let mut reused = Vec::new();
    for record in prior["seats"].as_array().into_iter().flatten() {
        if record["status"] != "completed"
            || record["exit_code"] != 0
            || super::parse_verdict_text(record["stdout_tail"].as_str().unwrap_or(""))
                != Some(SeatVerdict::Pass)
            || record["review_group"]["manifest_digest"] != digest
        {
            continue;
        }
        let Some(index) = record["review_group"]["index"]
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| index.checked_sub(1))
        else {
            continue;
        };
        let Some(older) = previous.parts.get(index) else {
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
fn reusable(
    old_manifest: &ReviewManifest,
    old: &super::ReviewPart,
    new_manifest: &ReviewManifest,
    new: &super::ReviewPart,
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
#[path = "review_part_acceptance_tests.rs"]
mod tests;
