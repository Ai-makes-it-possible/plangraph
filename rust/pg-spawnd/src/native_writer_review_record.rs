//! Native review record fields shared by legacy and batch writer execution.
use pg_worker_core::batch_steps::{Review, Verdict};
use serde_json::{json, Value};

/// Record a check-only acceptance for a genuine empty review route at this exact head.
pub(crate) fn record_writer_checks_only(record: &mut Value, head: &str) {
    record["writer_checks_only"] = json!({
        "head": head,
        "accepted_at": pg_worker_core::run::finalize::now(),
    });
}

/// Issue a batch checkpoint for an empty review route without recording a review seat.
pub(crate) fn offer_writer_checks(
    record: &mut Value,
    head: &str,
    writer: &str,
    run: &Value,
) -> Option<Review> {
    if run["head"] != head || run["status"] != super::REVIEW_DEFERRED {
        return None;
    }
    record_deferred_route(record, run);
    let mut run = run.clone();
    run["run_id"] = json!(writer);
    run["verdict"] = json!("ACCEPT");
    record["batch_review_receipts"][writer] = run;
    Some(Review {
        verdict: Verdict::Accept,
        review: writer.to_owned(),
    })
}

/// Store the exact reason the launcher offered no reviewer.
pub(super) fn record_deferred_route(record: &mut Value, review: &Value) {
    record["review_status"] = json!(super::REVIEW_DEFERRED);
    record["review_causes"] = review["causes"].clone();
}

/// Bind the checked batch head to either a reviewed acceptance or its deferred route.
pub(crate) fn admit_batch_push(
    record: &mut Value,
    head: &str,
    accepted: Value,
) -> Result<(), String> {
    if accepted["status"] == super::REVIEW_DEFERRED {
        record_deferred_route(record, &accepted);
        record_writer_checks_only(record, head);
    } else {
        record["review"] = accepted;
        if !record_head_acceptance(record, head) {
            return Err("accepted head has no native review seat evidence".into());
        }
    }
    Ok(())
}

/// Keep the seat decision available to schedule checks and record a provisional round verdict.
pub(crate) fn record_review(record: &mut Value, review: Value) {
    record["review_rounds"] = json!(record["review_rounds"].as_u64().unwrap_or(0) + 1);
    let verdict = if review["verdict"] == "ACCEPT" {
        json!("needs-check")
    } else {
        review["verdict"].clone()
    };
    let mut summary = json!({"head":review["head"], "run_id":review["run_id"], "verdict":verdict,
        "host":review["host"], "leg":review["leg"], "harness":review["harness"],
        "review_base":record["review_base"], "accepted_at":review["accepted_at"]});
    if let Some(text) = review["text"].as_str() {
        summary["high_med"] = json!(super::high_med(text));
    }
    if let Some(group) = review.get("seat_group") {
        summary["seat_group"] = group.clone();
        summary["seat_run_ids"] = review["seat_run_ids"].clone();
        if let Some(seats) = review["seats"].as_array() {
            summary["seats"] = json!(seats
                .iter()
                .map(|seat| {
                    let mut summary = json!({
                        "run_id":seat["run_id"], "leg":seat["leg"], "host":seat["host"],
                        "verdict":seat["verdict"], "accepted_at":seat["accepted_at"],
                        "witness_kind":seat["witness_kind"],
                    });
                    if let Some(note) = seat.get("family_note") {
                        summary["family_note"] = note.clone();
                    }
                    summary
                })
                .collect::<Vec<_>>());
        }
        if let Some(replaced) = review.get("replaced_run") {
            summary["replaced_run"] = replaced.clone();
        }
    }
    record["review"] = review;
    if record["reviews"].as_array().is_none() {
        record["reviews"] = json!([]);
    }
    record["reviews"].as_array_mut().unwrap().push(summary);
}

/// Bind an ACCEPT to the exact head's validated check result and preserve the seat evidence.
pub(crate) fn record_head_acceptance(record: &mut Value, head: &str) -> bool {
    let review = &record["review"];
    let checks = &record["fast_checks"];
    if review["verdict"] != "ACCEPT"
        || review["head"] != head
        || checks["head"] != head
        || checks["status"] != "passed"
    {
        return false;
    }
    let seat_runs = if review["seat_group"].is_string() {
        crate::native_writer_host::review_group::run_ids(review).ok()
    } else {
        review["run_id"]
            .as_str()
            .filter(|id| pg_worker_core::run::record::valid_run_id(id))
            .map(|id| vec![id.to_owned()])
    };
    if let Some(seat_runs) = seat_runs {
        let accepted_at = pg_worker_core::run::finalize::now();
        let mut acceptance = json!({
            "head":head, "accepted_at":accepted_at, "seat_runs":seat_runs, "fast_checks":checks,
        });
        if let (Some(session_id), Some(cwd)) =
            (record["session_id"].as_str(), record["cwd"].as_str())
        {
            acceptance["writer"] = json!({"session_id":session_id, "cwd":cwd});
        }
        let Some(summary) = record["reviews"]
            .as_array_mut()
            .and_then(|rows| rows.last_mut())
            .filter(|row| row["head"] == head)
        else {
            return false;
        };
        summary["verdict"] = json!("ACCEPT");
        summary["head_acceptance"] = acceptance;
        return true;
    }
    false
}
