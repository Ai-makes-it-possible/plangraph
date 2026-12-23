use super::{Attempt, Saved, HEDGE_SECONDS};
use crate::review_part_scope::ScopePlan;
use crate::review_split::{seat_verdict, SeatVerdict};
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
};
use pg_worker_core::{
    lockfile::{lock_private, LockError, LockGuard},
    review_finding::seat_decision,
    review_split::{digest, required_review_leg, ReviewLimits, ReviewManifest, REQUIRED_LEGS},
    review_text::AnswerDecision,
    run::record_io::atomic_write_private,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, time::Duration};

/// Name a review by what it reads and how it is asked: the registered repository, the manifest
/// (base, head, parts and criteria), the items, `review_of`, the items' review rounds and the
/// instructions. No checkout path is part of it, so a repeat from a fresh checkout meets the same
/// lock and the same saved attempts.
pub(crate) fn review_identity(
    args: &Args,
    checkout: &Path,
    manifest: &str,
    rounds: &Value,
) -> String {
    let card = &args["card"];
    let items: BTreeSet<&str> = card["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .chain([&card["item_key"], &card["item"]])
        .filter_map(Value::as_str)
        .collect();
    digest(
        &serde_json::to_vec(&json!([
            "review-v2",
            crate::checked_run_result::repository(card, checkout),
            manifest,
            items,
            args.get("review_of"),
            rounds,
            args.get("prompt"),
            card["review_criteria_digest"]
        ]))
        .expect("review identity serializes"),
    )
}

/// The item rounds a dispatch reviews. A blocked item gives no binding any more, so the rounds
/// last bound for the same review are kept: its saved dissent stays in reach.
pub(crate) fn review_rounds(
    state: &Path,
    unbound: &str,
    bound: Option<Value>,
) -> Result<Value, ToolError> {
    let directory = state.join("review-parts");
    let path = directory.join(format!("rounds-{unbound}.json"));
    let Some(rounds) = bound else {
        return Ok(std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null));
    };
    let unavailable = || parameter("review part state directory unavailable");
    std::fs::create_dir_all(&directory).map_err(|_| unavailable())?;
    atomic_write_private(&path, rounds.to_string().as_bytes()).map_err(|_| unavailable())?;
    Ok(rounds)
}

/// The families this call excludes: the writers' and any the caller names.
pub(crate) fn excluded_families(args: &Args) -> Vec<String> {
    args.get("writer_families")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// A finished seat of an excluded family neither counts nor breaks the join. Its dissent stays.
fn left_out(record: &Value, excluded: &[String]) -> bool {
    let family_excluded = record["chosen_leg"]["id"]
        .as_str()
        .and_then(required_review_leg)
        .is_some_and(|leg| excluded.iter().any(|family| leg.matches_family(family)));
    family_excluded && crate::runs::terminal(record) && {
        let answer = pg_worker_core::review_text::record_answer(record).unwrap_or_default();
        seat_decision(record, &answer).map(AnswerDecision::verdict)
            != Some(SeatVerdict::RequestChanges)
    }
}

/// The saved attempts this dispatch reads, in the order they were made.
pub(super) fn readable(state: &Path, attempts: &[Attempt], excluded: &[String]) -> Vec<Attempt> {
    attempts
        .iter()
        .filter(|attempt| {
            listed(state, &attempt.id).is_none_or(|record| !left_out(&record, excluded))
        })
        .cloned()
        .collect()
}

/// Name the attempt state one family slot keeps for a review.
pub(super) fn slot_key(review: &str, leg: &Value, dry: bool) -> String {
    digest(
        &serde_json::to_vec(&json!(["pinned-part-v3", review, leg, dry]))
            .expect("review slot identity serializes"),
    )
}

/// The record one reserved attempt currently gives, if it ever launched.
fn listed(state: &Path, id: &str) -> Option<Value> {
    let mut record = match crate::records::read_record(state, &json!(id)) {
        Ok(record) => record,
        // An owner that cannot be asked leaves its seat able to vote.
        Err(_) => {
            let mut record = crate::records::read_local_record(state, id).ok()?;
            record["status"] = json!("running");
            record
        }
    };
    crate::result_owner::hydrate_join(state, &mut record);
    Some(record)
}

/// Let one dispatch of a review run at a time. Only its holder admits seats or publishes a result.
/// The kernel lock ends with the process that holds it.
pub(crate) fn lock_review(
    state: &Path,
    review: &str,
    dry: bool,
    budget: Duration,
) -> Result<LockGuard, ToolError> {
    let kind = if dry { "review-dry" } else { "review" };
    let directory = state.join("review-parts");
    std::fs::create_dir_all(&directory)
        .map_err(|_| parameter("review part state directory unavailable"))?;
    lock_private(&directory.join(format!("{kind}-{review}.lock")), budget).map_err(|error| {
        parameter(match error {
            LockError::Timeout => "another dispatch of this review is running",
            LockError::Io(_) => "review lock is unavailable",
        })
    })
}

/// Complete the route's seats with every saved attempt of this review, in whichever family slot it
/// sits. The review lock keeps other calls from admitting seats while the list is read.
pub(crate) fn list_saved(
    state: &Path,
    review: &str,
    manifest: &ReviewManifest,
    seats: &mut Vec<Value>,
    excluded: &[String],
) -> Result<(), ToolError> {
    let directory = state.join("review-parts");
    for leg in REQUIRED_LEGS {
        let key = slot_key(review, &json!(leg.id), false);
        let saved = Saved::load(&directory.join(format!("{key}.json")), manifest.parts.len())?;
        for record in saved
            .attempts
            .iter()
            .flatten()
            .filter_map(|attempt| listed(state, &attempt.id))
        {
            match seats
                .iter_mut()
                .find(|seat| seat["run_id"] == record["run_id"])
            {
                Some(seat) => *seat = record,
                None => seats.push(record),
            }
        }
    }
    seats.retain(|seat| !left_out(seat, excluded));
    Ok(())
}

/// Refresh outstanding seats and keep each completed answer in the transport.
pub(crate) fn refresh_seats(state: &Path, groups: &mut [Value]) {
    for seat in groups
        .iter_mut()
        .filter_map(|group| group["seats"].as_array_mut())
        .flatten()
    {
        if seat["status"]
            .as_str()
            .is_some_and(pg_worker_core::review_completion::live)
        {
            if let Some(record) = seat["run_id"]
                .as_str()
                .and_then(|id| crate::records::read_local_record(state, id).ok())
            {
                *seat = record;
            }
        }
        crate::result_owner::hydrate_join(state, seat);
    }
}

/// Reserve configured capacity without waiting. Pinned family slots default to one seat.
pub(super) fn seat_policy(route: &Value, pinned_families: bool) -> Value {
    let mut policy = route["seat_admission"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut limits = policy
        .remove("legs")
        .and_then(|limits| limits.as_object().cloned())
        .unwrap_or_default();
    if pinned_families {
        for leg in route["legs"].as_array().into_iter().flatten() {
            if let Some(id) = leg["id"].as_str() {
                limits.entry(id).or_insert(json!(1));
            }
        }
    }
    policy.insert("legs".into(), Value::Object(limits));
    policy.insert("queue_wait_seconds".into(), json!(0));
    Value::Object(policy)
}

/// Read the best verdict, latest attempt and active start from persisted records.
pub(super) fn inspect(
    state: &Path,
    attempts: &[Attempt],
) -> (Option<(SeatVerdict, Value)>, Option<u64>, Option<Value>) {
    let mut best: Option<(SeatVerdict, Value)> = None;
    let mut active_since = None;
    let mut latest = None;
    for attempt in attempts {
        let Ok(mut record) = crate::records::read_record(state, &json!(attempt.id)) else {
            // A reserved ID without a saved record was interrupted before launch.
            continue;
        };
        crate::result_owner::hydrate_join(state, &mut record);
        latest = Some(record.clone());
        if !crate::runs::terminal(&record) {
            active_since = Some(attempt.dispatched);
        } else if let Some(verdict) = seat_verdict(state, &record) {
            if best.as_ref().is_none_or(|(prior_verdict, prior)| {
                if verdict == *prior_verdict {
                    record["ended"].as_f64().unwrap_or_default()
                        < prior["ended"].as_f64().unwrap_or_default()
                } else {
                    verdict == SeatVerdict::RequestChanges
                        || (verdict == SeatVerdict::Fail && *prior_verdict == SeatVerdict::Pass)
                }
            }) {
                best = Some((verdict, record));
            }
        }
    }
    (best, active_since, latest)
}

/// Respect the retry budget and the hedge interval of an active attempt.
pub(super) fn needs_attempt(
    count: usize,
    limit: usize,
    active_since: Option<u64>,
    now: u64,
) -> bool {
    count < limit && active_since.is_none_or(|since| now.saturating_sub(since) >= HEDGE_SECONDS)
}

/// Move to the next admitted leg when the prior seat yielded no review.
pub(super) fn next_leg<'a>(
    state: &Path,
    route: &'a Value,
    initial: &'a Value,
    latest: Option<&Value>,
    scopes: &ScopePlan,
    index: usize,
    allow_fallthrough: bool,
) -> Option<&'a Value> {
    let legs = route["legs"].as_array().map_or(&[][..], Vec::as_slice);
    let previous = latest
        .and_then(|record| record["attempts"].as_array())
        .and_then(|attempts| attempts.last())
        .map(|attempt| &attempt["leg"]["id"])
        .unwrap_or(&initial["id"]);
    let current = legs
        .iter()
        .find(|leg| leg["id"] == *previous)
        .unwrap_or(initial);
    let no_review = latest.is_some_and(|record| {
        crate::runs::terminal(record) && seat_verdict(state, record).is_none()
    });
    if !no_review {
        return Some(current);
    }
    if !allow_fallthrough {
        return None;
    }
    let part = &scopes.plan.manifest.parts[index];
    let previous = legs.iter().position(|leg| leg["id"] == current["id"])?;
    pg_worker_core::review_run::fallback_legs(&legs[previous + 1..]).find(|leg| {
        let limits = ReviewLimits::from_policy(&scopes.policy, leg);
        (scopes.inline || !crate::prompt::is_inline_only(leg))
            && scopes.plan.patches[index].len() <= limits.max_patch_bytes
            && part.changed_lines <= limits.max_changed_lines
            && part.file_count <= limits.max_files
    })
}

#[cfg(test)]
#[path = "review_part_attempt_tests.rs"]
mod tests;
