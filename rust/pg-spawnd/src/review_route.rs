//! Filter native review routes and resolve CLI harness selectors.
use super::{eligible, kind, NEON_MEDIUM};
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
};
use pg_worker_core::review_split::retired_argon_review;
use serde_json::{json, Value};

/// The refusal of `select` when the route has no leg of the selector's harness.
pub(crate) const NO_LEG: &str = "no admitted CLI review leg";
/// Apply Rust review exclusions at the adapter boundary, then resolve a CLI selector.
pub(crate) fn select(args: &Args, text: String) -> Result<String, ToolError> {
    let kind = kind(args);
    if kind.is_none() && args.get("role").and_then(Value::as_str) != Some("review") {
        return Ok(text);
    }
    if args
        .get("leg")
        .and_then(Value::as_str)
        .is_some_and(retired_argon_review)
    {
        return Err(parameter("Argon is retired from the review route"));
    }
    let mut plan: Value =
        serde_json::from_str(&text).map_err(|_| parameter("invalid review route"))?;
    remove_retired_review_legs(&mut plan);
    let Some(kind) = kind else {
        return Ok(plan.to_string());
    };
    let harness = if kind == "agy-cli" { "agy" } else { "claude" };
    let legs: Vec<_> = plan["legs"]
        .as_array()
        .ok_or_else(|| parameter("invalid review route"))?
        .iter()
        // D-6957 blocks selection even if a route still carries the held leg.
        .filter(|l| eligible(l) && l["harness"] == harness && l["model"] != NEON_MEDIUM)
        .cloned()
        .collect();
    plan["first_leg"] = legs.first().cloned().ok_or_else(|| parameter(NO_LEG))?;
    plan["legs"] = json!(legs);
    Ok(plan.to_string())
}

/// Drop retired seats from the route and its candidate, slot, and fallback projections.
fn remove_retired_review_legs(plan: &mut Value) {
    let retired = |row: &Value| {
        [
            row.as_str(),
            row["id"].as_str(),
            row["model"].as_str(),
            row["leg"].as_str(),
        ]
        .into_iter()
        .flatten()
        .any(retired_argon_review)
    };
    let Some(fields) = plan.as_object_mut() else {
        return;
    };
    for field in [
        "legs",
        "review_seats",
        "seat_coverage",
        "smart_review_candidates",
        "candidates",
        "skipped",
    ] {
        if let Some(legs) = fields.get_mut(field).and_then(Value::as_array_mut) {
            legs.retain(|row| !retired(row));
        }
    }
    if fields.get("first_leg").is_some_and(retired) {
        let first = fields
            .get("legs")
            .and_then(|legs| legs.get(0))
            .cloned()
            .unwrap_or(Value::Null);
        fields.insert("first_leg".into(), first);
    }
    if fields.get("static_v0").is_some_and(retired) {
        fields.remove("static_v0");
    }
    if let Some(limits) = fields
        .get_mut("seat_admission")
        .and_then(|policy| policy.get_mut("legs"))
        .and_then(Value::as_object_mut)
    {
        limits.retain(|leg, _| !retired_argon_review(leg));
    }
}
