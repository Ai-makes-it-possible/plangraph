//! Writes the overlay's order and exclusions into an adapter plan.

use crate::errors::{RefusalKind, ToolError};
use serde_json::{json, Value};

/// The plan's arrays, besides `legs` and `skipped`, that a launch can take a leg from.
const LAUNCH_LISTS: [&str; 3] = ["review_seats", "seat_coverage", "smart_review_candidates"];

/// Set on a review plan whose selected first seat was dropped and has no seat to take its place.
const SEAT_LOST: &str = "health_seat_lost";

/// The route reasons that send one selected smart seat through its own admission.
const SMART_REASONS: [&str; 2] = ["smart_review_seat", "smart_review_muse_seat"];

/// No leg of such a plan may take the lost seat's slot: admission answers as for a limited leg,
/// which starts the fallback pair, or refuses a request that forbids it.
pub(crate) fn require_seat(plan: &Value) -> Result<(), ToolError> {
    if plan[SEAT_LOST] != true {
        return Ok(());
    }
    Err(ToolError::Refused {
        kind: RefusalKind::Spawn,
        message: "seat_leg_limited: health closed the selected review seat; use the fallback seats"
            .into(),
        legs: vec![],
    })
}

/// Whether the drop takes the selected first seat of a smart route, or the last selected seat.
fn seat_lost(plan: &Value, dropped: &[&str]) -> bool {
    let is_dropped = |leg: &Value| leg["id"].as_str().is_some_and(|id| dropped.contains(&id));
    let first = &plan["first_leg"];
    if !is_dropped(first) {
        return false;
    }
    let smart = plan["reasons"].as_array().is_some_and(|reasons| {
        SMART_REASONS
            .iter()
            .any(|smart| reasons.iter().any(|reason| reason == smart))
    });
    let seats = plan["review_seats"].as_array();
    smart
        || seats.is_some_and(|seats| {
            seats.iter().any(|seat| seat["id"] == first["id"]) && seats.iter().all(is_dropped)
        })
}

/// Put the legs at `kept` positions in that order and remove the `dropped` IDs from every list a
/// launch reads. Each dropped leg is added to `skipped`; fields the overlay does not know stay.
pub(crate) fn rewrite(plan: &mut Value, kept: &[usize], dropped: &[&str]) {
    let original = plan["legs"].as_array().cloned().unwrap_or_default();
    let lost = seat_lost(plan, dropped);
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
        plan["first_leg"] = if selected_first && !lost && seat.is_object() {
            seat
        } else {
            kept.first().cloned().unwrap_or(Value::Null)
        };
    }
    plan["legs"] = json!(kept);
    if lost {
        plan[SEAT_LOST] = json!(true);
        for field in LAUNCH_LISTS {
            plan[field] = json!([]);
        }
        if let Some(reasons) = plan["reasons"].as_array_mut() {
            reasons.retain(|reason| !SMART_REASONS.iter().any(|smart| reason == smart));
        }
    }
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
