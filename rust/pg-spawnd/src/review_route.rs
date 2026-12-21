//! Filter native review routes and resolve CLI harness selectors.
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
    review_order_catalog::{self, HELIUM_LEG},
};
use pg_worker_core::review_split::retired_argon_review;
use serde_json::{json, Value};

#[path = "review_route_policy.rs"]
pub(crate) mod policy;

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
    if leg["harness"] == "agy" && leg["model"] == review_order_catalog::helium().model() {
        return leg["id"] == HELIUM_LEG;
    }
    matches!(
        (leg["harness"].as_str(), leg["model"].as_str()),
        (Some("agy"), Some("gemini-4-hydrogen-high"))
            | (Some("agy" | "claude"), Some(SONNET_HIGH_MODEL))
    )
}

/// The refusal of `select` when the route has no leg of the selector's harness.
pub(crate) const NO_LEG: &str = "no admitted CLI review leg";
/// Classify only availability refusals emitted by a supported review selector.
pub(crate) fn selector_unavailable(message: &str) -> bool {
    message == NO_LEG
        || message.split_once(' ').is_some_and(|(selector, reason)| {
            matches!(selector, "agy-cli" | "claude-cli" | HELIUM_LEG)
                && matches!(reason, WITNESS_REFUSAL | PROTECTED_REFUSAL)
        })
}

const WITNESS_REFUSAL: &str =
    "would place an unwitnessed review leg ahead of a witness-capable leg";
const PROTECTED_REFUSAL: &str = "would change the first leg of a protected review route";

/// Apply the catalog to admitted reviews and resolve either CLI transport selector.
pub(crate) fn select(args: &Args, text: String) -> Result<String, ToolError> {
    let kind = kind(args);
    if kind.is_none() && args.get("role").and_then(Value::as_str) != Some("review") {
        return Ok(text);
    }
    let requested = args
        .get("leg")
        .and_then(Value::as_str)
        .or_else(|| args.get("model").and_then(Value::as_str));
    if requested.is_some_and(retired_argon_review) {
        return Err(parameter("Argon is retired from the review route"));
    }
    let helium = review_order_catalog::helium();
    let pinned = requested.is_some_and(|name| name == HELIUM_LEG || name == helium.model());
    let mut plan =
        Value::Object(serde_json::from_str(&text).map_err(|_| parameter("invalid review route"))?);
    let had_leg = !plan["first_leg"].is_null()
        || plan["legs"].as_array().is_some_and(|legs| !legs.is_empty());
    remove_unavailable_review_legs(&mut plan);
    let guarded = policy::guarded(args, &plan);
    if guarded {
        plan[policy::PROTECTED] = json!(true);
        if let Some(candidates) = rows_mut(&mut plan, "smart_review_candidates") {
            candidates.clear();
        }
    } else if pinned || requested.is_none() || kind.is_some() {
        apply_ordinary_order(&mut plan);
    }
    if let Some(selector) = kind {
        let harness = if selector == "agy-cli" {
            "agy"
        } else {
            "claude"
        };
        select_transport(&mut plan, selector, guarded, |leg| {
            eligible(leg) && leg["harness"] == harness
        })?;
    } else if pinned {
        select_transport(&mut plan, HELIUM_LEG, guarded, |leg| {
            leg["id"] == HELIUM_LEG
        })?;
    } else if had_leg
        && plan["first_leg"].is_null()
        && plan["legs"].as_array().is_none_or(Vec::is_empty)
    {
        return Err(parameter("no admitted review leg"));
    }
    if pinned && args.get("no_fallthrough") == Some(&json!(true)) {
        plan["legs"].as_array_mut().unwrap().truncate(1);
    }
    Ok(plan.to_string())
}

/// Select the first eligible seat, stopping fallthrough at the next witness boundary.
fn select_transport(
    plan: &mut Value,
    selector: &str,
    guarded: bool,
    accepts: impl Fn(&Value) -> bool,
) -> Result<(), ToolError> {
    let legs = plan["legs"]
        .as_array()
        .ok_or_else(|| parameter("invalid review route"))?;
    let first = legs.iter().position(&accepts);
    // A protected Helium pin may name the existing planner template, which still cannot
    // be replaced on this route.
    let prospective = first
        .or_else(|| {
            (selector == HELIUM_LEG && guarded)
                .then(|| {
                    legs.iter()
                        .position(|leg| leg["id"] == review_order_catalog::helium().planner_leg)
                })
                .flatten()
        })
        .ok_or_else(|| parameter(NO_LEG))?;
    if legs[..prospective].iter().any(policy::witness_boundary) {
        return Err(parameter(format!("{selector} {WITNESS_REFUSAL}")));
    }
    if guarded && (first.is_none() || plan["first_leg"]["id"] != legs[prospective]["id"]) {
        return Err(parameter(format!("{selector} {PROTECTED_REFUSAL}")));
    }
    plan["first_leg"] = legs[prospective].clone();
    if selector == HELIUM_LEG {
        plan["legs"].as_array_mut().unwrap()[..=prospective].rotate_right(1);
        return Ok(());
    }
    let legs = plan["legs"].as_array().unwrap();
    let selected = legs[prospective..]
        .iter()
        .take_while(|leg| !policy::witness_boundary(leg))
        .filter(|leg| accepts(leg))
        .cloned()
        .collect::<Vec<_>>();
    plan["legs"] = json!(selected);
    Ok(())
}

/// Bind and rank serving seats while retaining the planner's admission and coverage assignments.
fn apply_ordinary_order(plan: &mut Value) {
    let alias = review_order_catalog::helium();
    let Some(legs) = plan["legs"].as_array() else {
        return;
    };
    if legs.is_empty() {
        return;
    }
    let bind_alias = legs.iter().any(|leg| leg["id"] == alias.planner_leg)
        && !legs.iter().any(|leg| leg["id"] == HELIUM_LEG);
    let bind_leg = |leg: &mut Value| {
        if bind_alias && leg["id"] == alias.planner_leg {
            leg["id"] = json!(HELIUM_LEG);
            leg["model"] = json!(alias.model());
        }
        if muse_rank_id(leg).is_some() {
            leg["effort"] = json!("max");
        }
    };
    for key in ["legs", "review_seats", "muse_pair_slots"] {
        for leg in rows_mut(plan, key).into_iter().flatten() {
            bind_leg(leg);
        }
    }
    let rank = |leg: &Value| {
        review_order_catalog::native_rank(muse_rank_id(leg).or_else(|| leg["id"].as_str()))
    };
    let legs = plan["legs"].as_array_mut().unwrap();
    policy::order_between_witnesses(legs, rank);
    let first = legs[0].clone();
    let order: Vec<_> = legs.iter().map(|leg| leg["id"].clone()).collect();
    let muse_ids: Vec<_> = legs
        .iter()
        .filter(|leg| muse_rank_id(leg).is_some())
        .map(|leg| leg["id"].clone())
        .collect();
    if bind_alias {
        rekey_planner_seat(plan, &alias.planner_leg);
    }
    bind_smart_first(plan, &first);
    plan["first_leg"] = first;
    let position = |id: &Value| {
        order
            .iter()
            .position(|candidate| candidate == id)
            .unwrap_or(order.len())
    };
    for (field, key) in [
        ("review_seats", "id"),
        ("seat_coverage", "leg"),
        ("candidates", "leg"),
    ] {
        if let Some(rows) = rows_mut(plan, field) {
            rows.sort_by_key(|row| position(&row[key]));
            if field == "candidates" {
                for row in rows.iter_mut().filter(|row| muse_ids.contains(&row["leg"])) {
                    row["effort"] = json!("max");
                }
            }
        }
    }
    if let Some(smart) = rows_mut(plan, "smart_review_candidates").filter(|ids| !ids.is_empty()) {
        *smart = order
            .iter()
            .filter(|id| {
                smart.contains(id)
                    || *id == HELIUM_LEG
                    || muse_ids.contains(id)
                    || *id == pg_worker_core::review_split::REQUIRED_LEGS[1].id
            })
            .cloned()
            .collect();
    }
}

/// Use the newly preferred smart seat when the old planner would fall back to its weak pair.
fn bind_smart_first(plan: &mut Value, first: &Value) {
    let muse = plan["review_seats"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|leg| muse_rank_id(leg).is_some())
        .cloned();
    let weak_pair = rows_mut(plan, "reasons")
        .into_iter()
        .flatten()
        .find(|reason| **reason == "smart_review_weak_pair")
        .filter(|_| first["id"] == HELIUM_LEG);
    if let Some(reason) = weak_pair {
        *reason = json!(if muse.is_some() {
            "smart_review_muse_seat"
        } else {
            "smart_review_seat"
        });
        plan["smart_review_candidates"] = json!([HELIUM_LEG]);
        promote_weak_pair(plan, first, muse);
    } else if crate::seat_fallback::smart_alternates(plan).is_some() {
        crate::review_health::rebind_first_seat(plan, first);
    }
}

/// Promote Helium with the weak pair's writer coverage and retain its seated Muse companion.
fn promote_weak_pair(plan: &mut Value, first: &Value, muse: Option<Value>) {
    let previous = plan["first_leg"]["id"].clone();
    if let Some(coverage) = rows_mut(plan, "seat_coverage") {
        let first_coverage = coverage
            .iter()
            .find(|row| row["leg"] == previous)
            .or_else(|| coverage.first())
            .cloned();
        coverage.retain(|row| muse.as_ref().is_some_and(|leg| row["leg"] == leg["id"]));
        if let Some(Value::Object(mut row)) = first_coverage {
            row.insert("leg".into(), first["id"].clone());
            coverage.insert(0, Value::Object(row));
        }
    }
    plan["review_seats"] = json!(std::iter::once(first.clone())
        .chain(muse)
        .collect::<Vec<_>>());
}

/// Keep identity-based joins on the serving seat while leaving writer snapshots intact.
fn rekey_planner_seat(plan: &mut Value, planner: &str) {
    let rekey = |id: &mut Value| {
        if *id == planner {
            *id = json!(HELIUM_LEG);
        }
    };
    for field in ["seat_coverage", "candidates"] {
        for row in rows_mut(plan, field).into_iter().flatten() {
            if let Some(id) = row.get_mut("leg") {
                rekey(id);
            }
            if field == "candidates" && row["leg"] == HELIUM_LEG && row.get("model").is_some() {
                row["model"] = json!(review_order_catalog::helium().model());
            }
        }
    }
    for id in rows_mut(plan, "smart_review_candidates")
        .into_iter()
        .flatten()
    {
        rekey(id);
    }
    if let Some(id) = plan.get_mut("static_v0") {
        rekey(id);
    }
    if let Some(limits) = plan
        .get_mut("seat_admission")
        .and_then(|policy| policy.get_mut("legs"))
        .and_then(Value::as_object_mut)
    {
        if let Some(limit) = limits.remove(planner) {
            limits.entry(HELIUM_LEG).or_insert(limit);
        }
    }
}

/// Update optional route projections only when the adapter supplied them.
fn rows_mut<'a>(plan: &'a mut Value, field: &str) -> Option<&'a mut Vec<Value>> {
    plan.get_mut(field).and_then(Value::as_array_mut)
}

/// Use the Go seat's catalog rank for its native Muse transport when installed.
fn muse_rank_id(leg: &Value) -> Option<&str> {
    if crate::muse::is_muse(leg) {
        crate::muse::leg()["before"][0].as_str()
    } else {
        leg["id"]
            .as_str()
            .filter(|id| review_order_catalog::muse_rank(Some(id)))
    }
}

/// Drop retired or held seats from selectable slots and fallback projections.
fn remove_unavailable_review_legs(plan: &mut Value) {
    let unavailable = |id: &str| {
        retired_argon_review(id) || matches!(id, NEON_MEDIUM | "agy-gemini-4-neon-medium")
    };
    let matches_identity = |row: &Value, predicate: fn(&str) -> bool| {
        [
            row.as_str(),
            row["id"].as_str(),
            row["model"].as_str(),
            row["leg"].as_str(),
        ]
        .into_iter()
        .flatten()
        .any(predicate)
    };
    let withheld = |row: &Value| matches_identity(row, unavailable);
    let Some(fields) = plan.as_object_mut() else {
        return;
    };
    for field in [
        "legs",
        "review_seats",
        "muse_pair_slots",
        "seat_coverage",
        "smart_review_candidates",
        "candidates",
    ] {
        if let Some(legs) = fields.get_mut(field).and_then(Value::as_array_mut) {
            legs.retain(|row| !withheld(row));
        }
    }
    if let Some(rows) = fields.get_mut("skipped").and_then(Value::as_array_mut) {
        rows.retain(|row| !matches_identity(row, retired_argon_review));
    }
    if fields.get("first_leg").is_some_and(withheld) {
        let first = fields
            .get("legs")
            .and_then(|legs| legs.get(0))
            .cloned()
            .unwrap_or(Value::Null);
        fields.insert("first_leg".into(), first);
    }
    if fields.get("static_v0").is_some_and(withheld) {
        fields.remove("static_v0");
    }
    if let Some(limits) = fields
        .get_mut("seat_admission")
        .and_then(|policy| policy.get_mut("legs"))
        .and_then(Value::as_object_mut)
    {
        limits.retain(|leg, _| !unavailable(leg));
    }
}

#[cfg(test)]
#[path = "review_route_tests.rs"]
mod tests;
