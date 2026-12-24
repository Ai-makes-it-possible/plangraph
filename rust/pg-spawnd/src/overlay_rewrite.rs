//! Writes the overlay's order and exclusions into an adapter plan.

use serde_json::{json, Value};

/// The plan's arrays, besides `legs` and `skipped`, that a launch can take a leg from.
const LAUNCH_LISTS: [&str; 3] = ["review_seats", "seat_coverage", "smart_review_candidates"];

/// Put the legs at `kept` positions in that order and remove the `dropped` IDs from every list a
/// launch reads. Each dropped leg is added to `skipped`; fields the overlay does not know stay.
pub(crate) fn rewrite(plan: &mut Value, kept: &[usize], dropped: &[&str]) {
    let original = plan["legs"].as_array().cloned().unwrap_or_default();
    let selected_first = !plan["first_leg"]["id"].is_null()
        && plan["review_seats"][0]["id"] == plan["first_leg"]["id"];
    for field in LAUNCH_LISTS.into_iter().chain(["skipped"]) {
        if let Some(rows) = plan.get_mut(field).and_then(Value::as_array_mut) {
            rows.retain(|row| {
                ![row.as_str(), row["id"].as_str(), row["leg"].as_str()]
                    .into_iter()
                    .flatten()
                    .any(|id| dropped.contains(&id))
            });
        }
    }
    let kept: Vec<Value> = kept.iter().map(|&at| original[at].clone()).collect();
    if plan["first_leg"].is_object() {
        // A surviving selected seat stays first; its coverage names it.
        let seat = plan["review_seats"][0].clone();
        plan["first_leg"] = if selected_first && seat.is_object() {
            seat
        } else {
            kept.first().cloned().unwrap_or(Value::Null)
        };
    }
    plan["legs"] = json!(kept);
    if !dropped.is_empty() {
        let mut skipped = plan["skipped"].as_array().cloned().unwrap_or_default();
        skipped.extend(
            dropped
                .iter()
                .map(|id| json!({"leg": id, "reason": "health_open"})),
        );
        plan["skipped"] = json!(skipped);
    }
}
