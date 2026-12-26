//! Join independently verified native comparison receipts without losing a rejection.
use super::review_group;
use pg_worker_core::run::record_io::atomic_write_private;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

/// Preserve the exact comparison head in a deferral while reporting the whole writer head.
pub(super) fn overall_status(mut result: Value, head: &str) -> Value {
    if result["comparison_head"].is_null() {
        result["comparison_head"] = result["head"].clone();
    }
    result["head"] = json!(head);
    result
}

/// Return an actionable verdict even if another required comparison has no receipt yet.
pub(super) fn finish_partial(
    head: &str,
    results: Vec<Value>,
    other: Result<Value, String>,
    reviews: &Path,
    tag: &str,
    mixed: bool,
) -> Result<Value, String> {
    if results
        .iter()
        .any(|row| row["verdict"] == "REQUEST_CHANGES")
    {
        let mut joined = join_comparisons(head, results, reviews, tag, mixed)?;
        let incomplete = match other {
            Ok(result) => result,
            Err(reason) => json!({"reason":reason}),
        };
        add_incomplete(&mut joined, incomplete);
        Ok(joined)
    } else {
        other.map(|mut result| {
            let mut receipts = results;
            if let Some(seats) = result["review_comparisons"].as_array_mut() {
                receipts.append(seats);
            }
            if !receipts.is_empty() {
                result["review_comparisons"] = json!(receipts);
            }
            overall_status(result, head)
        })
    }
}

/// Retain every unresolved scope when assembling a rejection across comparisons.
fn add_incomplete(result: &mut Value, incomplete: Value) {
    if result["incomplete_review"].is_null() {
        result["incomplete_review"] = incomplete;
    } else {
        let mut prior = result["incomplete_review"].take();
        add_incomplete(&mut prior, incomplete);
        result["incomplete_review"] = prior;
    }
}

/// Combine complete commit scopes or independent configured seats into a writer verdict.
pub(super) fn join_comparisons(
    head: &str,
    results: Vec<Value>,
    reviews: &Path,
    tag: &str,
    mixed: bool,
) -> Result<Value, String> {
    let mut runs = BTreeSet::new();
    let mut families = BTreeSet::new();
    let mut receipts = Vec::new();
    for result in &results {
        if !mixed {
            let family = result["reader_family"]
                .as_str()
                .ok_or("configured seat has no verified family")?;
            if !families.insert(family) {
                return Err("configured readers served the same family".into());
            }
        }
        let ids = if let Some(scopes) = result["review_comparisons"].as_array() {
            if scopes.is_empty() || scopes.iter().any(|scope| scope["head"] != result["head"]) {
                return Err("commit review has invalid configured seat coverage".into());
            }
            scopes
                .iter()
                .map(|scope| {
                    scope["run_id"]
                        .as_str()
                        .ok_or("review run id missing")
                        .map(str::to_owned)
                })
                .collect::<Result<Vec<_>, _>>()?
        } else if result["seat_group"].is_string() {
            review_group::run_ids(result)?
        } else {
            vec![result["run_id"]
                .as_str()
                .ok_or("review run id missing")?
                .to_owned()]
        };
        for id in ids {
            if !pg_worker_core::run::record::valid_run_id(&id) || !runs.insert(id.clone()) {
                return Err("review comparison has an invalid or duplicate run id".into());
            }
            let seat = result["seats"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(
                    result["review_comparisons"]
                        .as_array()
                        .into_iter()
                        .flatten(),
                )
                .find(|seat| seat["run_id"] == id)
                .unwrap_or(result);
            receipts.push(
                json!({"head":result["head"], "run_id":id, "leg":seat["leg"],
                "host":seat["host"], "reader_family":seat["reader_family"],
                "vote_evidence":seat["vote_evidence"],
                "verdict":seat["verdict"], "accepted_at":seat["accepted_at"],
                "comparison_base":seat.get("comparison_base").filter(|value| !value.is_null())
                    .unwrap_or(&result["comparison_base"]),
                "comparison_head":seat.get("comparison_head").filter(|value| !value.is_null())
                    .unwrap_or(&result["comparison_head"]),
                "test_gap":seat["test_gap"], "tested":seat["tested"]}),
            );
        }
    }
    let primary = results
        .iter()
        .rev()
        .find(|result| result["head"] == head)
        .or_else(|| results.last())
        .ok_or("review comparisons are empty")?;
    let verdict = if results.iter().all(|row| row["verdict"] == "ACCEPT") {
        "ACCEPT"
    } else {
        "REQUEST_CHANGES"
    };
    let text = crate::native_writer::review_record::joined_answers(head, verdict, &results);
    let path = reviews.join(format!("{tag}-comparisons.txt"));
    atomic_write_private(&path, text.as_bytes()).map_err(|error| error.to_string())?;
    let gaps = results
        .iter()
        .chain(&receipts)
        .filter_map(|row| row["test_gap"].as_str())
        .collect::<BTreeSet<_>>();
    let accepted_at = results
        .iter()
        .filter_map(|row| {
            let accepted = &row["accepted_at"];
            let seconds = accepted.as_f64().or_else(|| {
                let timestamp = chrono::DateTime::parse_from_rfc3339(accepted.as_str()?).ok()?;
                Some(timestamp.timestamp_millis() as f64 / 1000.0)
            })?;
            Some((seconds, accepted))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, value)| value);
    let mut joined = json!({"head":head, "verdict":verdict, "status":"completed", "text":text,
        "accepted_at":accepted_at.filter(|_| verdict == "ACCEPT"),
        "test_gap":(!gaps.is_empty()).then(|| gaps.into_iter().collect::<Vec<_>>().join("\n")),
        "path":path, "tested":results.iter().all(|row| row["tested"] == true),
        "run_id":primary["run_id"], "leg":primary["leg"], "host":primary["host"],
        "harness":primary["harness"], "review_comparisons":receipts});
    for incomplete in results
        .iter()
        .filter_map(|result| result.get("incomplete_review"))
    {
        add_incomplete(&mut joined, incomplete.clone());
    }
    Ok(joined)
}

#[test]
fn native_review_extracts_findings_before_joining_seats() {
    let dir = tempfile::tempdir().unwrap();
    let finding = "FINDING: MED src.rs:8 error - ENTRY POINT main.rs:3";
    let first = json!({"head":"head","run_id":"run-first","verdict":"ACCEPT","text":"VERDICT: ACCEPT\n```"});
    let second =
        json!({"head":"head","run_id":"run-second","verdict":"REQUEST_CHANGES","text":finding});
    let joined = join_comparisons("head", vec![first, second], dir.path(), "joined", true).unwrap();
    assert!(
        pg_worker_core::review_split::unquoted_lines(joined["text"].as_str().unwrap())
            .any(|line| line == finding)
    );
}

/// A compound receipt keeps each seat's evidence even when the overall review must reject.
#[test]
fn native_review_partial_verdict_keeps_request_changes_and_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let accepted = json!({"head":"left","run_id":"run-left","leg":"fixture",
        "verdict":"ACCEPT","test_gap":"none: tests refused","accepted_at":12});
    let rejected = json!({"head":"right","run_id":"run-right","leg":"fixture",
        "verdict":"REQUEST_CHANGES","text":"FINDING: MED example"});
    let joined = finish_partial(
        "right",
        vec![accepted.clone(), rejected],
        Ok(json!({"status":"deferred_to_batch_seat"})),
        dir.path(),
        "fixture",
        true,
    )
    .unwrap();
    assert_eq!(joined["verdict"], "REQUEST_CHANGES");
    assert_eq!(joined["test_gap"], "none: tests refused");
    assert_eq!(joined["review_comparisons"][0]["accepted_at"], 12);
    assert!(joined["accepted_at"].is_null());
    let passed = join_comparisons("left", vec![accepted], dir.path(), "accept", true).unwrap();
    assert_eq!(passed["accepted_at"], 12);
}
/// Preserve votes already read and make the outstanding seat retryable.
pub(super) fn comparison_wait(
    reviews: &Path,
    comparison: &super::scopes::Comparison<'_>,
    index: usize,
    results: Vec<Value>,
    mut waiting: Value,
) -> Result<Value, String> {
    let reason = waiting["reason"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| waiting["causes"][0]["reason"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "no admitted reader available for comparison".into());
    let next = waiting["expected_end"]
        .as_f64()
        .or_else(|| waiting["next_try"].as_f64())
        .or_else(|| {
            waiting["causes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|cause| {
                    ["limited_until", "reset_at", "next_try"]
                        .iter()
                        .find_map(|field| cause[field].as_f64())
                })
                .min_by(f64::total_cmp)
        })
        .unwrap_or_else(|| pg_worker_core::run::finalize::now() + 60.0);
    waiting["status"] = json!("deferred_to_batch_seat");
    waiting["reason"] = json!(reason);
    waiting["next_try"] = json!(next);
    waiting["comparison_base"] = json!(comparison.range.0);
    waiting["position"] = json!(index + 1);
    finish_partial(
        comparison.admission_head,
        results,
        Ok(waiting),
        reviews,
        comparison.tag,
        false,
    )
}
