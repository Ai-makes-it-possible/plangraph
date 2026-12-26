//! Filter native review routes and resolve CLI harness selectors.
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
};
use pg_worker_core::review_split::retired_argon_review;
pub(crate) use pg_worker_core::review_text::DIRECT_SONNET_MODEL;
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

/// Resolve exact models and leg IDs, or a short family name through Keeper's aliases.
pub(crate) fn reader_rank(
    order: &[String],
    leg: &Value,
    canonical: &std::collections::HashMap<String, String>,
) -> usize {
    order
        .iter()
        .position(|name| {
            let name = name.trim();
            let exact = [leg["id"].as_str(), leg["model"].as_str()]
                .into_iter()
                .flatten()
                .any(|value| value.eq_ignore_ascii_case(name));
            let family = leg["family"]
                .as_str()
                .and_then(|family| canonical.get(family));
            exact
                || (name.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    && family.is_some()
                    && family == canonical.get(name))
        })
        .unwrap_or(order.len())
}

/// Select alternatives for one comparison seat from the planner's admitted route.
pub(crate) fn comparison_seat<'a>(
    plan: &'a Value,
    excluded: &[String],
    required: Option<&str>,
    paired: bool,
    order: &[String],
    python: &dyn Fn() -> std::process::Command,
) -> Result<Vec<(&'a str, String)>, String> {
    let admitted = plan["legs"].as_array().map_or(&[][..], Vec::as_slice);
    let membership = plan["review_seats"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let legs: Vec<_> = admitted
        .iter()
        .filter(|leg| {
            leg["tool_mode"] == "tools"
                && (required.is_some()
                    || !paired
                    || membership.iter().any(|seat| seat["id"] == leg["id"]))
        })
        .collect();
    let names = legs
        .iter()
        .filter_map(|leg| leg["family"].as_str())
        .chain(excluded.iter().map(String::as_str))
        .chain(order.iter().map(|name| name.trim()))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let canonical = pg_worker_core::writer_families::keeper_families(&names, python)?;
    let excluded = excluded
        .iter()
        .filter_map(|family| canonical.get(family))
        .collect::<std::collections::BTreeSet<_>>();
    let mut candidates: Vec<_> = legs
        .into_iter()
        .filter_map(|leg| {
            let family = canonical.get(leg["family"].as_str()?)?;
            if excluded.contains(family) || required.is_some_and(|needed| family != needed) {
                return None;
            }
            let id = leg["id"].as_str()?;
            Some((reader_rank(order, leg, &canonical), id, family.clone()))
        })
        .collect();
    candidates.sort_by_key(|(rank, _, _)| *rank);
    Ok(candidates
        .into_iter()
        .map(|(_, id, family)| (id, family))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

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
