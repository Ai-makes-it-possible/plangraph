//! Join observed review outcomes to the verified pull request and its landing cutoff.
use super::{pr_number, runs, BTreeMap, BTreeSet, Chart, Cohort, Path, Value};
use pg_worker_core::{
    lane_delete::valid_sha,
    review_split::{self, SeatVerdict},
    review_text,
    run::review_signal::is_origin_copy,
};

/// Name unresolved membership even when there is no envelope identifying its pull requests.
pub(super) fn membership_conflicts<'a>(rounds: &mut Chart, gaps: &'a [Value]) -> BTreeSet<&'a str> {
    let landings_with = |reason: &str| -> BTreeSet<&'a str> {
        gaps.iter()
            .filter(|gap| gap["reason"] == reason)
            .filter_map(|gap| gap["landed_sha"].as_str())
            .collect()
    };
    let unknown = landings_with("membership_unknown").len();
    let conflicts = landings_with("membership_conflict");
    if unknown > 0 {
        rounds.explain(&format!(
            "Landings with unknown pull request membership: {unknown}."
        ));
    }
    if !conflicts.is_empty() {
        rounds.explain(&format!(
            "Landings with conflicting pull request membership: {}.",
            conflicts.len()
        ));
    }
    conflicts
}

/// Use the writer's PR-bound round summaries as the index into the exact-head receipt store.
pub(super) fn stored_heads<'a>(
    rounds: &mut Chart,
    state: &Path,
    cohort: &Cohort,
    records: impl Iterator<Item = &'a Value>,
    repo: &str,
    whole: &mut BTreeMap<u64, BTreeSet<String>>,
) {
    for (&pr, part) in &cohort.parts {
        if !valid_sha(&part.head) {
            continue;
        }
        match review_split::read_review_join(state, &part.head) {
            Ok(Some(receipt))
                if joined_result(&receipt, &part.head, part.at) == Some(SeatVerdict::Pass) =>
            {
                whole.entry(pr).or_default().insert(part.head.clone());
            }
            Ok(None) => {}
            Ok(Some(_)) => rounds.explain("A stored joined review could not be verified."),
            Err(_) => rounds.explain("A stored joined review could not be read."),
        }
    }

    let mut missing = BTreeMap::<u64, BTreeSet<&str>>::new();
    for record in records {
        let Some(pr) = pr_number(record, repo) else {
            continue;
        };
        let Some(part) = cohort.parts.get(&pr) else {
            continue;
        };
        let heads = whole.entry(pr).or_default();
        for row in review_rows(record, part.at) {
            let Some((head, verdict)) = claimed_result(row) else {
                continue;
            };
            if heads.contains(head) {
                continue;
            }
            if reviewed_result(row, part.at).is_none()
                && !has_stored_result(state, head, part.at, verdict)
            {
                missing.entry(pr).or_default().insert(head);
                continue;
            }
            heads.insert(head.to_owned());
        }
    }
    let incomplete = missing
        .iter()
        .filter(|(pr, heads)| heads.iter().any(|head| !whole[*pr].contains(*head)))
        .count();
    if incomplete > 0 {
        rounds.explain(&format!("Landed pull requests with missing or unusable stored split review history: {incomplete}."));
    }
}

fn has_stored_result(state: &Path, head: &str, landed: i64, expected: SeatVerdict) -> bool {
    let matches = |stored: Result<Option<Value>, String>| {
        stored
            .ok()
            .flatten()
            .is_some_and(|receipt| joined_result(&receipt, head, landed) == Some(expected))
    };
    matches(review_split::read_review_history(state, head))
        || (expected == SeatVerdict::Pass && matches(review_split::read_review_join(state, head)))
}

/// Read saved writer outcomes, with a merge cutoff and validated evidence for split reviews.
pub(super) fn reviewed_heads(record: &Value, landed: i64) -> impl Iterator<Item = &str> {
    review_rows(record, landed).filter_map(move |row| reviewed_result(row, landed))
}

fn review_rows(record: &Value, landed: i64) -> impl Iterator<Item = &Value> {
    record["reviews"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&record["review"]))
        .filter(move |row| runs::seconds(&row["accepted_at"]).is_none_or(|at| at <= landed))
}

fn claimed_result(row: &Value) -> Option<(&str, SeatVerdict)> {
    let head = row["head"].as_str().filter(|head| valid_sha(head))?;
    let verdict = match row["verdict"].as_str()? {
        "ACCEPT" => SeatVerdict::Pass,
        "REQUEST_CHANGES" => SeatVerdict::RequestChanges,
        _ => return None,
    };
    Some((head, verdict))
}

fn scoped(row: &Value) -> bool {
    [
        "seat_group",
        "review_group",
        "seat_run_ids",
        "review_parts_receipt",
    ]
    .into_iter()
    .any(|field| !row[field].is_null())
}

fn reviewed_result(row: &Value, landed: i64) -> Option<&str> {
    let (head, verdict) = claimed_result(row)?;
    (!scoped(row) || joined_result(&row["review_parts_receipt"], head, landed) == Some(verdict))
        .then_some(head)
}

fn joined_result(receipt: &Value, head: &str, landed: i64) -> Option<SeatVerdict> {
    let (_, join) = review_split::inspected_review_join(receipt, head, &[]).ok()?;
    // A request for changes closes the round even when other scopes have no passing seats yet.
    if !matches!(
        join.verdict,
        SeatVerdict::Pass | SeatVerdict::RequestChanges
    ) {
        return None;
    }
    receipt["seats"]
        .as_array()?
        .iter()
        .filter(|seat| {
            seat["run_id"]
                .as_str()
                .is_some_and(|id| join.delivered.contains_key(id))
        })
        .all(|seat| {
            let seen = seat["head_sha"].as_str();
            runs::seconds(&seat["ended"]).is_none_or(|end| end <= landed)
                && seen.is_some_and(|head| {
                    review_text::record_answer(seat).is_some_and(|answer| {
                        review_split::parse_head_line_text(&answer).as_deref() == Some(head)
                            && names_only_head(&answer, head)
                    })
                })
        })
        .then_some(join.verdict)
}

/// A legacy answer may omit HEAD because its completed record already binds the head.
fn names_only_head(answer: &str, head: &str) -> bool {
    review_split::unquoted_lines(answer)
        .filter(|line| review_split::key_tail(line, "HEAD").is_some())
        .all(|line| review_split::parse_head_line_text(line).as_deref() == Some(head))
}

/// Verify a completed unscoped reviewer using the same answer checks as queue votes.
pub(super) fn whole_seat(record: &Value) -> Option<&str> {
    if record["role"] != "review"
        || !record["review_group"].is_null()
        || !record["review_shadow_for"].is_null()
        || is_origin_copy(record)
    {
        return None;
    }
    let head = record["head_sha"].as_str().filter(|head| valid_sha(head))?;
    review_text::stated_identity(&record["served_family"])?;
    let answer = review_text::record_answer(record)?;
    if !names_only_head(&answer, head) {
        return None;
    }
    let verdict = review_text::completed_seat_verdict(record, &answer)?.verdict();
    (verdict == SeatVerdict::Pass
        || verdict == SeatVerdict::RequestChanges
            && !crate::review::part_report::findings(record).is_empty())
    .then_some(head)
}
