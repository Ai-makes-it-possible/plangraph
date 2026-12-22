//! Filter native review routes and resolve CLI harness selectors.
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
};
use pg_worker_core::review_split::{retired_argon_review, DIRECT_SONNET_MODEL};
use serde_json::{json, Value};

const NEON_MEDIUM: &str = "gemini-4-neon-medium";
pub(crate) const SONNET_HIGH_MODEL: &str = "claude-sonnet-5-5-high";

/// Read a native CLI review harness selector from the requested leg.
pub(crate) fn kind(args: &Args) -> Option<&str> {
    args.get("leg")
        .and_then(Value::as_str)
        .filter(|s| ["agy-cli", "claude-cli"].contains(s))
}

/// Admit supported native review models after removing retired Argon seats.
pub(crate) fn eligible(leg: &Value) -> bool {
    matches!(
        (leg["harness"].as_str(), leg["model"].as_str()),
        (Some("agy"), Some("gemini-4-hydrogen-high" | NEON_MEDIUM))
            | (Some("agy" | "claude"), Some(SONNET_HIGH_MODEL))
            | (Some("claude"), Some(DIRECT_SONNET_MODEL))
    )
}

/// The refusal of `select` when the route has no leg of the selector's harness.
pub(crate) const NO_LEG: &str = "no admitted CLI review leg";

/// Keep a single seat's assignment and coverage aligned after liveness reordering.
pub(crate) fn align_single_seat(card: &Value, plan: &mut Value) {
    if card["required_review_pair"] == true || !plan["first_leg"].is_object() {
        return;
    }
    if plan["review_seats"]
        .as_array()
        .is_some_and(|seats| seats.len() == 1)
    {
        plan["review_seats"] = json!([plan["first_leg"]]);
        let leg = plan["first_leg"]["id"].clone();
        if let Some(coverage) = plan["seat_coverage"]
            .as_array_mut()
            .and_then(|rows| rows.first_mut())
        {
            coverage["leg"] = leg;
        }
    }
}
/// Apply Rust review exclusions at the adapter boundary, then resolve a CLI selector.
pub(crate) fn select(args: &Args, text: String) -> Result<String, ToolError> {
    let kind = kind(args);
    if kind.is_some()
        && args
            .get("card")
            .is_some_and(|card| card["required_review_pair"] == true)
    {
        return Err(parameter(
            "required_review_pair requires an unpinned review route",
        ));
    }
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
    let had_leg = !plan["first_leg"].is_null()
        || plan["legs"].as_array().is_some_and(|legs| !legs.is_empty());
    remove_retired_review_legs(&mut plan);
    let Some(kind) = kind else {
        if had_leg
            && plan["first_leg"].is_null()
            && plan["legs"].as_array().is_none_or(Vec::is_empty)
        {
            return Err(parameter("no admitted review leg"));
        }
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
    align_single_seat(args.get("card").unwrap_or(&Value::Null), &mut plan);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The direct Claude selector accepts the current model behind the stable leg ID.
    #[test]
    fn direct_sonnet_selector_preserves_the_serving_model() {
        let args = json!({"role":"review","leg":"claude-cli"});
        let leg = json!({"id":SONNET_HIGH_MODEL,"model":DIRECT_SONNET_MODEL,
                         "harness":"claude","effort":"high"});
        let plan = json!({"first_leg":leg,"legs":[leg],"review_seats":[leg]});
        let selected = select(args.as_object().unwrap(), plan.to_string())
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let selected: Value = serde_json::from_str(&selected).unwrap();
        assert_eq!(selected["first_leg"], leg);
    }

    #[test]
    fn pinned_selector_refuses_a_card_that_requests_a_pair() {
        for leg in ["agy-cli", "claude-cli"] {
            let args = json!({"role":"review","leg":leg,"card":{"required_review_pair":true}});
            let error = select(args.as_object().unwrap(), "{}".into()).unwrap_err();
            assert_eq!(
                error.into_error_data().message,
                "required_review_pair requires an unpinned review route"
            );
        }
    }

    /// A route consisting solely of retired seats has no admitted leg.
    #[test]
    fn all_argon_review_route_is_refused() {
        let args = json!({"role":"review"});
        let leg = json!({"id":"agy-gemini-4-argon-low","harness":"agy"});
        let plan = json!({"first_leg":leg,"legs":[leg]});
        let result = select(args.as_object().unwrap(), plan.to_string());
        assert_eq!(
            result
                .expect_err("all legs are retired")
                .into_error_data()
                .message,
            "no admitted review leg"
        );
    }

    /// Direct launches can name an Argon leg by id or model.
    #[test]
    fn request_for_launch_refuses_retired_argon_review_legs() {
        let adapter = crate::launch::LaunchAdapter::from_lookup(&|_| None);
        let state = tempfile::tempdir().unwrap();
        for leg in [
            json!({"id":"agy-gemini-4-argon-low"}),
            json!({"model":"gemini-4-argon-medium"}),
        ] {
            let mut request = json!({"role":"review","leg":leg});
            let result =
                adapter.request_for_launch(state.path(), &mut request, std::time::Duration::ZERO);
            let Err(error) = result else {
                panic!("retired review leg reached launch");
            };
            assert_eq!(
                error.into_error_data().message,
                "Argon is retired from the review route"
            );
        }
    }
}
