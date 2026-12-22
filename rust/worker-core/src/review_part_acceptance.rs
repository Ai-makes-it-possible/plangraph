//! Require independently served verdicts for every pinned manifest scope.
use super::{ReviewManifest, SeatVerdict, CODEX_REVIEW_LEG, CODEX_REVIEW_MODEL};
use crate::review_text::{completed_seat_verdict, record_answer, AnswerDecision};
use crate::run::record::valid_run_id;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One required-review candidate and its serving family and effort.
#[derive(Debug)]
pub struct ReviewSeat {
    pub id: &'static str,
    pub family: &'static str,
    pub effort: Option<&'static str>,
}

/// Repository-capable review families eligible for the split and queue fallback chain.
pub const REQUIRED_LEGS: [ReviewSeat; 5] = [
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
    ReviewSeat {
        id: CODEX_REVIEW_LEG,
        family: "openai",
        effort: Some("medium"),
    },
];

/// Number of outside families an explicit pair card requests per scope.
pub const REQUIRED_SEATS: usize = 2;

/// Require a second reviewer only when the review card explicitly requests a pair.
pub fn review_seat_count(card: &Value) -> usize {
    if card["required_review_pair"] == true {
        REQUIRED_SEATS
    } else {
        1
    }
}

/// The direct subscription model behind the stable Sonnet review leg ID.
pub const DIRECT_SONNET_MODEL: &str = "claude-sonnet-5-6";

/// Match versioned reports while binding the witness to the requested Sonnet generation.
pub fn sonnet_model_matches(requested: &str, reported: &str) -> bool {
    let requested = match requested {
        "claude-sonnet-5-5" | "claude-sonnet-5-5-high" => "claude-sonnet-5-5",
        DIRECT_SONNET_MODEL => DIRECT_SONNET_MODEL,
        _ => return false,
    };
    reported == requested
        || reported
            .strip_prefix(requested)
            .is_some_and(|suffix| suffix.starts_with('-'))
}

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
                ("anthropic", "claude") | ("muse", "meta") | ("openai", "gpt")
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
    if families.len() != required.len() || families.is_empty() {
        return Err("invalid split review range or required families".into());
    }
    join_votes(manifest, expected_head, families.len(), votes, |family| {
        families.contains(family)
    })
    .map(|(verdict, _)| verdict)
}

/// Check the run and scope binding shared by votes and guard rejections.
fn scope_matches(manifest: &ReviewManifest, digest: &str, vote: &PartVote<'_>) -> bool {
    vote.head == manifest.head
        && vote.manifest_digest == digest
        && valid_run_id(vote.run)
        && manifest
            .parts
            .get(vote.index)
            .is_some_and(|part| part.digest == vote.patch_digest)
}

/// Require enough distinct eligible families on every individual scope.
fn join_votes<'a>(
    manifest: &ReviewManifest,
    expected_head: &str,
    required: usize,
    votes: impl IntoIterator<Item = PartVote<'a>>,
    eligible: impl Fn(&str) -> bool,
) -> Result<(SeatVerdict, BTreeSet<usize>), String> {
    if expected_head != manifest.head || manifest.parts.len() < 2 {
        return Err("invalid split review range or required families".into());
    }
    let digest = manifest.digest();
    let mut runs = BTreeSet::new();
    let mut matrix = BTreeMap::new();
    for vote in votes {
        if !scope_matches(manifest, &digest, &vote)
            || !eligible(vote.family)
            || !runs.insert(vote.run)
            || matrix
                .insert((vote.family, vote.index), vote.verdict)
                .is_some()
        {
            return Err("split review witness does not match a unique manifest slot".into());
        }
    }
    let mut coverage = vec![0; manifest.parts.len()];
    for ((_, index), verdict) in &matrix {
        if *verdict == SeatVerdict::Pass {
            coverage[*index] += 1;
        }
    }
    let covered: BTreeSet<_> = coverage
        .into_iter()
        .enumerate()
        .filter_map(|(index, count)| (count >= required).then_some(index))
        .collect();
    let verdict = [SeatVerdict::RequestChanges, SeatVerdict::Fail]
        .into_iter()
        .find(|outcome| matrix.values().any(|verdict| verdict == outcome))
        .unwrap_or(if covered.len() == manifest.parts.len() {
            SeatVerdict::Pass
        } else {
            SeatVerdict::Pending
        });
    Ok((verdict, covered))
}

/// Evaluated witness and coverage state shared by spare dispatch and receipt validation.
pub struct ReviewJoin {
    pub verdict: SeatVerdict,
    pub covered: BTreeSet<usize>,
    pub passing_families: BTreeSet<String>,
    pub has_review: bool,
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
    if group["manifest_digest"].as_str() != Some(&manifest.digest()) {
        return Err("split review manifest digest differs".into());
    }
    let records = group["seats"]
        .as_array()
        .ok_or("split review witnesses missing")?;
    let join = evaluate_review_join(
        &manifest,
        head,
        writers,
        records,
        group["reused"].as_array().into_iter().flatten(),
        &group["reuse_manifest"],
        review_seat_count(group),
    )?;
    Ok((join.verdict, join.passing_families))
}

/// Evaluate current and reused seats against the same manifest for dispatch and landing.
pub fn evaluate_review_join<'a>(
    manifest: &ReviewManifest,
    head: &str,
    writers: &[String],
    records: impl IntoIterator<Item = &'a Value>,
    reused: impl IntoIterator<Item = &'a Value>,
    prior: &Value,
    count: usize,
) -> Result<ReviewJoin, String> {
    if !manifest
        .parts
        .iter()
        .any(|part| part.name.as_deref() == Some("integration"))
    {
        return Err("split review manifest has no integration scope".into());
    }
    let digest = manifest.digest();
    let shared_prior = prior_manifest(prior)?;
    let proofs: BTreeMap<_, _> = reused
        .into_iter()
        .filter_map(|proof| Some((proof["run_id"].as_str()?, proof)))
        .collect();
    let mut votes = Vec::new();
    let mut passing_families = BTreeSet::new();
    let mut pending = false;
    let mut guard_failed = false;
    for record in records {
        pending |= record["status"]
            .as_str()
            .is_some_and(crate::review_completion::live);
        if record["role"] != "review" {
            continue;
        }
        let text = record_answer(record).unwrap_or_default();
        let Some(decision) = completed_seat_verdict(record, &text) else {
            continue;
        };
        let verdict = decision.verdict();
        if decision == AnswerDecision::GuardFailure {
            let scope = PartVote::from_record(record, "", verdict)
                .ok_or("split review scope binding missing")?;
            if record["head_sha"] != head || !scope_matches(manifest, &digest, &scope) {
                return Err(
                    "split review guard rejection does not match its manifest scope".into(),
                );
            }
            guard_failed = true;
            continue;
        }
        let leg = record["chosen_leg"]["id"]
            .as_str()
            .and_then(required_review_leg)
            .ok_or("split review serving leg is outside the required chain")?;
        let codex = leg.id == CODEX_REVIEW_LEG && record["chosen_leg"]["harness"] != "opencode";
        if codex && !codex_session_witnessed(record) {
            continue;
        }
        let family = record["served_family"]
            .as_str()
            .ok_or("split review has no serving family")?;
        let seen = record["head_sha"]
            .as_str()
            .ok_or("split review has no witnessed head")?;
        let witnessed = codex
            || record["witness_kind"] == "response-side-gateway-call-log"
            || (leg.family == "anthropic"
                && record["chosen_leg"]["harness"] == "claude"
                && record["witness_kind"] == "cli_reported"
                && record["served_model"].as_str().is_some_and(|model| {
                    let requested = record["chosen_leg"]["model"].as_str().unwrap_or(leg.id);
                    sonnet_model_matches(requested, model)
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
            vote.index = receipt::reused_index(manifest, &vote, proof, shared_prior.as_ref())?;
            vote.head = head;
            vote.manifest_digest = &digest;
        }
        if verdict == SeatVerdict::Pass {
            passing_families.insert(family.to_owned());
        }
        votes.push(vote);
    }
    let has_review = pending || guard_failed || !votes.is_empty();
    let (verdict, covered) = join_votes(manifest, head, count, votes, |_| true)?;
    let verdict = match verdict {
        SeatVerdict::RequestChanges | SeatVerdict::Fail => verdict,
        _ if guard_failed => SeatVerdict::Fail,
        SeatVerdict::Pass if pending => SeatVerdict::Pending,
        _ => verdict,
    };
    Ok(ReviewJoin {
        verdict,
        covered,
        passing_families,
        has_review,
    })
}

/// Verify the session proof travels with the same job, final attempt and scope.
fn codex_session_witnessed(record: &Value) -> bool {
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

#[path = "review_part_receipt.rs"]
mod receipt;
use receipt::prior_manifest;
pub use receipt::{
    compact_receipt, publish_review_join, read_review_history, read_review_join,
    reusable_part_receipts, save_review_history,
};

#[cfg(test)]
#[path = "review_part_acceptance_tests.rs"]
mod tests;
