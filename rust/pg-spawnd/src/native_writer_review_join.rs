//! Join independently verified native comparison receipts without losing a rejection.
use super::review_group;
use pg_worker_core::run::record_io::atomic_write_private;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

/// Preserve the exact comparison head in a deferral while reporting the whole writer head.
pub(super) fn overall_status(mut result: Value, head: &str) -> Value {
    result["comparison_head"] = result["head"].clone();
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
        joined["incomplete_review"] = match other {
            Ok(result) => result,
            Err(reason) => json!({"reason":reason}),
        };
        Ok(joined)
    } else {
        other.map(|result| overall_status(result, head))
    }
}

/// Keep complete independent receipts for an identical comparison in an ancestor round.
pub(super) fn reuse_comparison(
    previous: &Value,
    base: &str,
    head: &str,
    pair: bool,
) -> Option<Value> {
    let seats: Vec<_> = previous["review_comparisons"]
        .as_array()?
        .iter()
        .filter(|seat| seat["comparison_head"] == head && seat["comparison_base"] == base)
        .collect();
    let primary = *seats.first()?;
    if seats.len() < if pair { 2 } else { 1 }
        || seats
            .iter()
            .any(|seat| seat["verdict"] != "ACCEPT" || seat["head"] != primary["head"])
    {
        return None;
    }
    let mut result = primary.clone();
    result["review_comparisons"] = json!(seats);
    result["tested"] = json!(seats.iter().all(|seat| seat["tested"] == true));
    result["text"] = json!(format!("Previously accepted comparison {base}..{head}."));
    Some(result)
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
    let sections = results
        .iter()
        .map(|row| {
            format!(
                "Review comparison {} ({})\n{}",
                row["head"],
                row["leg"],
                row["text"].as_str().unwrap_or_default().trim_end()
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let text = format!("{sections}\n\nHEAD: {head}\nVERDICT: {verdict}\n");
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
    Ok(
        json!({"head":head, "verdict":verdict, "status":"completed", "text":text,
        "accepted_at":accepted_at.filter(|_| verdict == "ACCEPT"),
        "test_gap":(!gaps.is_empty()).then(|| gaps.into_iter().collect::<Vec<_>>().join("\n")),
        "path":path, "tested":results.iter().all(|row| row["tested"] == true),
        "run_id":primary["run_id"], "leg":primary["leg"], "host":primary["host"],
        "harness":primary["harness"], "review_comparisons":receipts}),
    )
}

/// Reuse requires the same comparison and the current number of passing receipts.
#[test]
fn native_review_reuses_only_the_exact_accepted_comparison() {
    let mut prior = json!({"review_comparisons":[
        {"comparison_head":"scope","comparison_base":"base","head":"prior",
         "run_id":"run-first","leg":"fixture","verdict":"ACCEPT"}]});
    assert!(reuse_comparison(&prior, "other-base", "scope", false).is_none());
    assert!(reuse_comparison(&prior, "base", "scope", true).is_none());
    let reused = reuse_comparison(&prior, "base", "scope", false).unwrap();
    assert_eq!(reused["head"], "prior");
    assert_eq!(reused["review_comparisons"][0]["run_id"], "run-first");
    prior["review_comparisons"][0]["verdict"] = json!("REQUEST_CHANGES");
    assert!(reuse_comparison(&prior, "base", "scope", false).is_none());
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
