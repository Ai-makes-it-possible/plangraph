//! Native review record fields shared by legacy and batch writer execution.
use pg_worker_core::batch_steps::ReviewRouteCause;
use serde_json::{json, Value};

/// Locate the head that still needs review, including older checks-only receipts.
pub(crate) fn deferred_head(record: &Value) -> Option<&str> {
    record["review_deferred_head"]
        .as_str()
        .or_else(|| record["writer_checks_only"]["head"].as_str())
}

/// Decode the native review transport's typed cause.
pub(crate) fn route_cause(review: &Value) -> Result<ReviewRouteCause, String> {
    serde_json::from_value::<ReviewRouteCause>(review["cause"].clone())
        .ok()
        .filter(ReviewRouteCause::valid)
        .ok_or_else(|| "deferred review did not return a valid routing cause".into())
}

/// Bind the reason to the current head and clear any authority to publish it.
pub(crate) fn record_deferral(record: &mut Value, head: &str, cause: &ReviewRouteCause) {
    record["review_status"] = json!(super::REVIEW_DEFERRED);
    record["review_deferred_head"] = json!(head);
    record["review_deferred_base"] = record["review_base"].clone();
    record["review_cause"] = json!(cause);
    record["review_causes"] = json!(cause.reasons);
    record["status_line"] = json!("DEFERRED");
    let remove_review = record["review"]["head"] == head || record["review"]["verdict"] == "ACCEPT";
    let fields = record.as_object_mut().expect("native writer record");
    for field in [
        "check_fix_from",
        "accepted_check_fix",
        "push_pending",
        "writer_checks_only",
        "review_test_status",
        "pushed",
    ] {
        fields.remove(field);
    }
    if remove_review {
        fields.remove("review");
    }
    for review in record["reviews"].as_array_mut().into_iter().flatten() {
        if review["head_acceptance"]["head"] == head {
            if let Some(fields) = review.as_object_mut() {
                fields.remove("head_acceptance");
            }
        }
    }
}

/// Save the latest review and its per-seat witness status in the round history.
pub(crate) fn record_review(record: &mut Value, review: Value) {
    if review["head"].is_string()
        && ["ACCEPT", "REQUEST_CHANGES"].contains(&review["verdict"].as_str().unwrap_or(""))
    {
        let fields = record.as_object_mut().expect("native writer record");
        for field in [
            "review_status",
            "review_deferred_head",
            "review_deferred_base",
            "review_cause",
            "review_causes",
            "writer_checks_only",
            "review_prior_attempt",
        ] {
            fields.remove(field);
        }
    }
    record["review_rounds"] = json!(record["review_rounds"].as_u64().unwrap_or(0) + 1);
    let mut summary = json!({"head":review["head"], "run_id":review["run_id"], "verdict":review["verdict"],
        "host":review["host"], "leg":review["leg"], "harness":review["harness"],
        "review_base":record["review_base"], "accepted_at":review["accepted_at"]});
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

/// Preserve the seat evidence and writer identity for the exact accepted head.
pub(crate) fn record_head_acceptance(record: &mut Value, head: &str) -> bool {
    let review = &record["review"];
    if review["verdict"] != "ACCEPT"
        || record["fast_checks"]["head"] != head
        || record["fast_checks"]["status"] != "passed"
        || deferred_head(record) == Some(head)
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
    if let Some(seat_runs) = seat_runs.filter(|_| review["head"] == head) {
        let accepted_at = pg_worker_core::run::finalize::now();
        let mut acceptance = json!({"head":head, "accepted_at":accepted_at, "seat_runs":seat_runs});
        if let (Some(session_id), Some(cwd)) =
            (record["session_id"].as_str(), record["cwd"].as_str())
        {
            acceptance["writer"] = json!({"session_id":session_id, "cwd":cwd});
        }
        let summary = record["reviews"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        summary["head_acceptance"] = acceptance;
        return true;
    }
    false
}
