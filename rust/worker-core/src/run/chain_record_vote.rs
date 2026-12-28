//! Judge the named seat in the batch writer's stored acceptance.
use super::{commit_id, record, value_roster};
use crate::run::{checked_review, review_signal::is_origin_copy};
use crate::{
    review_split::{self, SeatVerdict},
    review_text,
};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, sync::LazyLock};

/// List the marked entries in the writer's existing review store.
pub fn batch_vote_entries(writer: &Value) -> impl Iterator<Item = (&str, &Value)> {
    writer["batch_review_receipts"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, row)| row.get("batch_vote").is_some())
        .map(|(id, row)| (id.as_str(), row))
}

/// Read the named, unsplit acceptance for the exact current head.
pub fn batch_vote<'a>(writer: &'a Value, run: &str, head: &str) -> Option<super::BatchVote<'a>> {
    let writer_id = writer["run_id"]
        .as_str()
        .filter(|id| record::valid_run_id(id))?;
    let result = writer["batch_review_receipts"].get(run)?;
    let binding: super::BatchVoteBinding =
        serde_json::from_value(result["batch_vote"].clone()).ok()?;
    let items = value_roster(&writer["item_keys"])?;
    if writer["role"] != "implement"
        || is_origin_copy(writer)
        || !commit_id(head)
        || !record::valid_run_id(run)
        || result["run_id"] != run
        || result["head"] != head
        || result["verdict"] != "ACCEPT"
        || !result["review_parts_receipt"].is_null()
        || binding
            .item_keys
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            != items
    {
        return None;
    }
    let result = if let Some(seats) = result.get("seats") {
        let seats = seats.as_array()?;
        if seats
            .iter()
            .any(|seat| seat["head"] != head || seat["verdict"] != "ACCEPT")
            || result["text"].as_str().is_some_and(has_high)
        {
            return None;
        }
        let mut named = seats.iter().filter(|seat| seat["run_id"] == run);
        let primary = named.next().filter(|seat| seat["host"] == result["host"])?;
        if named.next().is_some() {
            return None;
        }
        primary
    } else {
        result
    };
    Some(super::BatchVote {
        writer_id,
        result,
        binding,
    })
}

/// Read the exact terminal artifact and accept only a passing, independent review.
pub fn judge_batch_vote(
    vote: &super::BatchVote<'_>,
    review: &Value,
    writers: &BTreeSet<String>,
    family: &str,
    artifact: impl FnOnce(u64) -> Option<Vec<u8>>,
) -> bool {
    let seat = vote.result;
    let head = seat["head"].as_str().unwrap_or_default();
    if review["run_id"] != seat["run_id"]
        || review["host"] != seat["host"]
        || (!review["native_writer_run"].is_null() && review["native_writer_run"] != vote.writer_id)
        || is_origin_copy(review)
        || !review["review_group"].is_null()
        || !review["review_shadow_for"].is_null()
        || review["head_sha"] != head
        || review["completion"]["head_sha"] != head
        || !review[checked_review::REPOSITORY].is_string()
        || review["verdict"]
            .as_str()
            .is_some_and(|verdict| !matches!(verdict, "pass" | "PASS" | "accept" | "ACCEPT"))
        || [review, &review["completion"]].iter().any(|row| {
            row.get("finish_reason").is_some()
                && !matches!(row["finish_reason"].as_str(), Some("stop" | "end_turn"))
        })
        || review_text::stated_identity(&review["served_model"]).is_none()
        || ["served_family", "served_model", "witness_kind"]
            .iter()
            .any(|field| !seat[*field].is_null() && seat[*field] != review[*field])
        || writers.is_empty()
        || !review_text::known_identity(family)
        || writers.contains(family)
    {
        return false;
    }
    let Some((checked, _)) = review[checked_review::REFERENCE]["attempt"]
        .as_u64()
        .and_then(|attempt| checked_review::load(review, attempt, artifact).ok())
    else {
        return false;
    };
    let witness = &checked["witness"];
    let Some(saved) = seat["text"].as_str() else {
        return false;
    };
    let Some(answer) = checked["answer"].as_str() else {
        return false;
    };
    checked["verdict"] == SeatVerdict::Pass.as_str()
        && witness["model"] == review["served_model"]
        && witness["family"] == review["served_family"]
        && witness["kind"] == review["witness_kind"]
        && [saved, answer]
            .into_iter()
            .all(|text| batch_answer_is_consistent(text, head, true))
        && review_text::record_answer(review)
            .is_none_or(|text| batch_answer_is_consistent(&text, head, false))
}

/// Require the vote fields on complete answers and reject contradictions even in a cached excerpt.
fn batch_answer_is_consistent(text: &str, head: &str, complete: bool) -> bool {
    if has_high(text) {
        return false;
    }
    let mut saw_head = false;
    let mut saw_verdict = false;
    let mut saw_coverage = false;
    for line in review_split::unquoted_lines(text) {
        if let Some(tail) = review_split::key_tail(line, "VERDICT") {
            if saw_verdict
                || review_split::parse_verdict_text(line) != Some(SeatVerdict::Pass)
                || VERDICT_WORD.find_iter(tail).any(|word| word.start() != 0)
            {
                return false;
            }
            saw_verdict = true;
        } else if let Some(tail) = review_split::key_tail(line, "HEAD") {
            if review_split::normalize_head_tail(tail) != head {
                return false;
            }
            saw_head = true;
        } else if review_split::has_files_read(line) {
            saw_coverage = true;
        } else if VERDICT_WORD.is_match(line) {
            return false;
        }
    }
    !complete || (saw_head && saw_verdict && saw_coverage)
}

/// Catch misplaced verdict words while allowing common short aliases in ordinary prose.
static VERDICT_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i:\b(?:accept|approve|pass|request[ _-]+changes|reject|fail|halt|no-go|blocked|pending)\b)",
        r"|\b(?:GO|FIX|CHANGE|CHANGES)\b|\bNO(?:[^\w-]|$)",
    ))
    .unwrap()
});

/// Recognize a HIGH even when a remark embeds a finding that resembles a zero tally.
fn has_high(text: &str) -> bool {
    names_high(text)
        || actionable_findings(text).any(|(level, _)| level == "HIGH")
        || review_split::unquoted_lines(text).any(|line| {
            HIGH.find_iter(line).any(|word| {
                line[word.end()..]
                    .trim_start_matches([' ', '\t', '`', '*', '_'])
                    .starts_with(':')
                    && !NO_FINDING.is_match(&line[word.start()..])
            })
        })
}

/// Parse severity-prefixed findings using the land queue's tally rules.
pub fn actionable_findings(answer: &str) -> impl Iterator<Item = (&str, String)> {
    review_split::unquoted_lines(answer).filter_map(|line| {
        let (level, tail) = review_text::finding_head(line)?;
        if !matches!(level, "HIGH" | "MED" | "LOW") {
            return None;
        }
        let text = format!("{level}{}", tail.trim_end());
        (!NO_FINDING.is_match(&text)).then_some((level, text))
    })
}

/// A finding line that only says there is none: `HIGH: none`, `MED findings: 0`, `HIGH-free`, a
/// tally. Anything else after the word makes it a finding, as in `HIGH: none of the callers`.
static NO_FINDING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:HIGH|MED|LOW)[`*_]*(?:-free\b|(?:[-/][A-Za-z]+)*",
        r"(?: (?:findings?|severity|issues?|count))*[\s:=|*_`]*",
        r"(?:none|zero|n/a|0|no(?: (?:findings?|issues?))?)(?: (?:findings?|found))?)",
        r"[\s`*_)\]]*(?:$|[.;](?:\s|$)|(?:[,|/]\s*)?(?:HIGH|MED|LOW|NIT)s?\b)",
    ))
    .unwrap()
});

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
