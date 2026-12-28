//! Judge the review receipt that the batch writer saved with its review step.
use super::{commit_id, record};
use crate::{
    review_split::{self, SeatVerdict, TestGaming},
    review_text::{self, AnswerDecision},
};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, sync::LazyLock};

/// Look up an exact-head batch vote in an existing writer's stored review results.
pub fn batch_vote<'a>(writer: &'a Value, run: &str, head: &str) -> Option<super::BatchVote<'a>> {
    let writer_id = writer["run_id"]
        .as_str()
        .filter(|id| record::valid_run_id(id))?;
    let result = writer.get("batch_review_receipts")?.get(run)?;
    let binding =
        serde_json::from_value::<super::BatchVoteBinding>(result.get("batch_vote")?.clone())
            .ok()?;
    if writer["role"] != "implement"
        || !commit_id(head)
        || result["run_id"] != run
        || result["head"] != head
        || binding.item_keys.is_empty()
        || binding.item_keys.len() > record::MAX_ITEM_KEYS
        || !binding
            .item_keys
            .iter()
            .all(|key| record::valid_item_key(key))
    {
        return None;
    }
    let seats = match result.get("seats") {
        None => std::slice::from_ref(result),
        Some(seats) => seats.as_array()?.as_slice(),
    };
    let mut ids = BTreeSet::new();
    if !seats.iter().all(|seat| {
        seat["head"] == head
            && seat["run_id"]
                .as_str()
                .is_some_and(|id| record::valid_run_id(id) && ids.insert(id))
    }) || !ids.contains(run)
        || match result["verdict"].as_str() {
            Some("ACCEPT") => seats.iter().any(|seat| seat["verdict"] != "ACCEPT"),
            Some("REQUEST_CHANGES") => !seats
                .iter()
                .any(|seat| seat["verdict"] == "REQUEST_CHANGES"),
            _ => true,
        }
    {
        return None;
    }
    Some(super::BatchVote {
        writer_id,
        result,
        binding,
        seats,
    })
}

/// Return just the marked entries of the existing review-result store.
pub fn batch_vote_entries(writer: &Value) -> impl Iterator<Item = (&str, &Value)> {
    writer["batch_review_receipts"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, entry)| entry.get("batch_vote").is_some())
        .map(|(id, entry)| (id.as_str(), entry))
}

/// One seat's effect on the exact head under review.
#[derive(Debug, PartialEq, Eq)]
pub enum BatchVoteDecision {
    Counts(String),
    Blocks,
    NoEvidence,
}

/// Judge one named seat against its stored completion and the consumer's canonical writer families.
pub fn judge_batch_vote(
    vote: &super::BatchVote<'_>,
    run: &str,
    review: Option<&Value>,
    head: &str,
    writers: &BTreeSet<String>,
    family: &str,
) -> BatchVoteDecision {
    use BatchVoteDecision::{Blocks, Counts, NoEvidence};
    let Some(seat) = vote.seats.iter().find(|seat| seat["run_id"] == run) else {
        return NoEvidence;
    };
    let Some(review) = review else {
        return NoEvidence;
    };
    if vote.result["head"] != head
        || review["run_id"] != run
        || review["native_writer_run"] != vote.writer_id
        || review["role"] != "review"
        || review["item_key"]
            .as_str()
            .is_some_and(|key| !vote.binding.item_keys.iter().any(|item| item == key))
        || review["head_sha"] != head
        || review["completion"]["head_sha"] != head
        || !review["host"].is_string()
        || seat["host"] != review["host"]
        || !review["review_shadow_for"].is_null()
        || !review["review_binding_error"].is_null()
        || !review_text::completed_seat(review)
        || !matches!(
            review["witness_kind"].as_str(),
            Some("native_harness" | "response-side-gateway-call-log" | "cli_reported")
        )
        || review_text::stated_identity(&review["served_model"]).is_none()
        || review_text::stated_identity(&review["served_family"]).is_none()
        || ["served_family", "served_model", "witness_kind"]
            .iter()
            .any(|field| !seat[*field].is_null() && seat[*field] != review[*field])
        || !consistent_completion(review, head)
        || writers.is_empty()
        || !review_text::known_identity(family)
        || writers.contains(family)
    {
        return NoEvidence;
    }
    let Some(answer) = batch_review_answer(seat, review) else {
        return NoEvidence;
    };
    let Some(saved) = seat["text"].as_str() else {
        return NoEvidence;
    };
    let (Some(answer_verdict), Some(saved_verdict)) =
        (verdict(&answer, head), verdict(saved, head))
    else {
        return NoEvidence;
    };
    if answer_verdict != saved_verdict
        || review_text::completed_seat_verdict(review, &answer)
            != Some(AnswerDecision::Review(answer_verdict))
        || match review["verdict"].as_str() {
            None => false,
            Some("pass" | "accept" | "ACCEPT") => answer_verdict != SeatVerdict::Pass,
            Some("request_changes" | "REQUEST_CHANGES" | "fix") => {
                answer_verdict != SeatVerdict::RequestChanges
            }
            Some("halt" | "fail" | "refused") => answer_verdict != SeatVerdict::Fail,
            Some(_) => true,
        }
    {
        return NoEvidence;
    }
    match (seat["verdict"].as_str(), answer_verdict) {
        (Some("REQUEST_CHANGES"), SeatVerdict::RequestChanges | SeatVerdict::Fail) => Blocks,
        (Some("ACCEPT"), SeatVerdict::Pass) if names_high(&answer) || names_high(saved) => Blocks,
        (Some("ACCEPT"), SeatVerdict::Pass)
            if [&answer[..], saved].iter().all(|text| {
                review_split::has_files_read(text)
                    && review_split::parse_test_gaming_text(text) == TestGaming::No
            }) =>
        {
            Counts(family.to_owned())
        }
        _ => NoEvidence,
    }
}

/// Read the stored answer, requiring the terminal digest when the run published one.
pub fn batch_review_answer(seat: &Value, review: &Value) -> Option<String> {
    let raw = review_text::record_answer(review);
    let proof = &review["checked_review_result"];
    if proof.is_null()
        && review["checked_review_repository"].is_null()
        && review["checked_review_gap"].is_null()
    {
        return raw;
    }
    if proof["version"] != 1
        || proof["attempt"].as_u64()? != review["attempts"].as_array()?.len() as u64
    {
        return None;
    }
    let saved = seat["text"].as_str()?;
    let candidates = [
        raw.as_deref(),
        Some(saved),
        saved.strip_prefix("TESTS: none: reviewer supplied no test result\n"),
    ];
    for text in candidates.into_iter().flatten() {
        if proof["answer_bytes"].as_u64() == Some(text.len() as u64)
            && proof["answer_digest"] == review_split::digest(text.as_bytes())
        {
            return Some(text.to_owned());
        }
    }
    None
}

/// Check the same terminal head, diff and serving identity recorded at admission and finish.
fn consistent_completion(review: &Value, head: &str) -> bool {
    let binding = &review["review_binding"];
    let completed = &review["completion"];
    let finish = |row: &Value| matches!(row["finish_reason"].as_str(), Some("stop" | "end_turn"));
    let serving = review["attempts"]
        .as_array()
        .and_then(|rows| rows.iter().rev().find(|row| row["status"] != "skipped"));
    let scope = &review["review_group"];
    let bound = !binding.is_null()
        && binding == &completed["review_binding"]
        && binding["head_sha"] == head
        && binding["base_sha"]
            .as_str()
            .is_some_and(|base| commit_id(base) && base != head)
        && binding["diff_sha256"]
            .as_str()
            .is_some_and(|digest| digest.len() == 64 && commit_id(digest));
    (bound || binding.is_null() && completed["review_binding"].is_null() && scope["head"] == head)
        && (finish(review) || finish(completed))
        && [review, completed]
            .iter()
            .all(|row| row.get("finish_reason").is_none() || finish(row))
        && serving.is_some_and(|attempt| {
            attempt["status"] == "completed"
                && attempt["served_model"] == review["served_model"]
                && (attempt["served_family"].is_null()
                    || attempt["served_family"] == review["served_family"])
                && attempt["witness_kind"] == review["witness_kind"]
                && (attempt.get("finish_reason").is_none() || finish(attempt))
        })
}

/// Require one consistent verdict and reject any explicit foreign head in the answer.
fn verdict(text: &str, head: &str) -> Option<SeatVerdict> {
    let mut lines = review_split::unquoted_lines(text)
        .filter(|line| review_split::key_tail(line, "VERDICT").is_some());
    let first = review_split::parse_verdict_text(lines.next()?)?;
    (lines.all(|line| review_split::parse_verdict_text(line) == Some(first))
        && !review_split::unquoted_lines(text).any(|line| {
            review_split::key_tail(line, "HEAD")
                .is_some_and(|value| review_split::normalize_head_tail(value) != head)
        }))
    .then_some(first)
}

static HIGH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bHIGH\b").unwrap());
/// What stands right before a `HIGH` that says there is none.
static NONE_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:^|[^A-Za-z0-9_.])(?:0|zero|without|not",
        r"|no(?: (?:new|open|remaining|unresolved|other|further))?",
        r"|(?:no findings?|none|nothing)(?: (?:of|at|rated|rated at))?)",
        r"(?: a| any)?[\s`*_(]*$",
    ))
    .unwrap()
});
/// What stands right after it: `HIGH: none`, `HIGH/MED: 0`, `HIGH-free`.
static NONE_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^[`*_]*(?:-free\b|(?:[-/][A-Za-z]+)*(?: (?:findings?|severity|issues?|count))*",
        r"[\s:=|*_`]*(?:(?:none|zero|n/a)\b|0(?:[\s,;|)\]*_`]|\.(?:\s|$)|$)",
        r"|no(?: findings?)?\s*(?:[.,;|)]|$)))",
    ))
    .unwrap()
});

/// A count of findings right after the word: nothing before it takes that back.
static COUNTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[`*_]*[\s:=|]+[1-9]").unwrap());

/// Whether a review rates something HIGH anywhere outside its quotes: the word, unless the words
/// around it say that there is none.
pub fn names_high(answer: &str) -> bool {
    review_split::unquoted_lines(answer).any(|line| {
        HIGH.find_iter(line).any(|word| {
            let (before, after) = (&line[..word.start()], &line[word.end()..]);
            COUNTED.is_match(after) || !NONE_BEFORE.is_match(before) && !NONE_AFTER.is_match(after)
        })
    })
}
