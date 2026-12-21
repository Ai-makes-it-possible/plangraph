//! Filter native review routes and resolve CLI harness selectors.
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
};
use pg_worker_core::review_split::retired_argon_review;
use serde_json::{json, Value};

#[path = "review_route_policy.rs"]
mod policy;
pub(crate) use policy::{
    guarded_review, guarded_single_review, preserve_order, sensitive_path, witnessed_leg,
};

pub(crate) const SONNET_HIGH_MODEL: &str = "claude-sonnet-5-5-high";
pub(crate) const HELIUM_ID: &str = "agy-gemini-helium-high";
const HELIUM_MODEL: &str = "gemini-helium-high";
const LEGACY_ID: &str = "agy-gemini-4-hydrogen-high";
const LEGACY_MODEL: &str = "gemini-4-hydrogen-high";

/// Read a native CLI review harness selector from the requested leg.
pub(crate) fn kind(args: &Args) -> Option<&str> {
    args.get("leg")
        .and_then(Value::as_str)
        .filter(|s| ["agy-cli", "claude-cli"].contains(s))
}

/// Admit supported native review models after removing retired Argon seats.
pub(crate) fn eligible(leg: &Value) -> bool {
    crate::muse::is_muse(leg)
        || matches!(
            (leg["harness"].as_str(), leg["model"].as_str()),
            (Some("agy"), Some(HELIUM_MODEL | "gemini-4-neon-high"))
                | (Some("agy" | "claude"), Some(SONNET_HIGH_MODEL))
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
    project_helium(&mut plan);
    if args.get("role").and_then(Value::as_str) == Some("review") {
        if guarded_review(args) {
            plan["review_order_protected"] = Value::Bool(true);
        }
        apply_native_review_order(args, &mut plan)?;
    }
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
    let admitted = plan["legs"]
        .as_array()
        .ok_or_else(|| parameter("invalid review route"))?;
    let legs: Vec<_> = admitted
        .iter()
        // D-6957 blocks selection even if a route still carries the held leg.
        .filter(|l| eligible(l) && l["harness"] == harness)
        .cloned()
        .collect();
    let first = legs.first().ok_or_else(|| parameter(NO_LEG))?;
    let mut before_first = admitted.iter().take_while(|leg| leg["id"] != first["id"]);
    if before_first.any(witnessed_leg) {
        return Err(parameter(format!(
            "{kind} would place an unwitnessed review leg ahead of a witness-capable leg"
        )));
    }
    if first["id"] == HELIUM_ID
        && first["id"] != plan["first_leg"]["id"]
        && plan["review_order_protected"] == true
    {
        return Err(parameter(format!(
            "{kind} would change the first leg of a protected review route"
        )));
    }
    bind_first(&mut plan, first.clone());
    plan["legs"] = json!(legs);
    Ok(plan.to_string())
}

/// Translate the review leg, references to its seat and its capacity key.
fn project_helium(plan: &mut Value) {
    let project_leg = |leg: &mut Value| {
        if leg["id"] == LEGACY_ID {
            leg["id"] = json!(HELIUM_ID);
            if leg["model"] == LEGACY_MODEL {
                leg["model"] = json!(HELIUM_MODEL);
            }
        }
    };
    if let Some(first) = plan.get_mut("first_leg") {
        project_leg(first);
    }
    for field in ["legs", "review_seats"] {
        for leg in plan
            .get_mut(field)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            project_leg(leg);
        }
    }
    for field in ["seat_coverage", "candidates"] {
        for row in plan
            .get_mut(field)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if row["leg"] == LEGACY_ID {
                row["leg"] = json!(HELIUM_ID);
            }
        }
    }
    for id in plan
        .get_mut("smart_review_candidates")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if *id == LEGACY_ID {
            *id = json!(HELIUM_ID);
        }
    }
    if let Some(limits) = plan
        .get_mut("seat_admission")
        .and_then(|policy| policy.get_mut("legs"))
        .and_then(Value::as_object_mut)
    {
        if let Some(limit) = limits.remove(LEGACY_ID) {
            limits.entry(HELIUM_ID).or_insert(limit);
        }
    }
}

/// A Helium selector refers to the review alias, including its bare model name.
pub(crate) fn helium_pinned(args: &Args) -> bool {
    args.get("leg")
        .or_else(|| args.get("model"))
        .and_then(Value::as_str)
        .is_some_and(|id| matches!(id, HELIUM_ID | HELIUM_MODEL))
}

/// Keep seats and coverage bound to the first leg when the route changes its selection.
pub(crate) fn bind_first(plan: &mut Value, first: Value) {
    let previous = std::mem::replace(&mut plan["first_leg"], first.clone());
    let Some(seats) = plan.get_mut("review_seats").and_then(Value::as_array_mut) else {
        return;
    };
    let same_family =
        |seat: &Value| first["family"].is_string() && seat["family"] == first["family"];
    let slot = seats
        .iter()
        .position(|seat| seat["id"] == first["id"])
        .or_else(|| seats.iter().position(same_family))
        .or_else(|| seats.iter().position(|seat| seat["id"] == previous["id"]))
        .or_else(|| (!seats.is_empty()).then_some(0));
    let Some(slot) = slot else {
        return;
    };
    let old = std::mem::replace(&mut seats[slot], first);
    seats[..=slot].rotate_right(1);
    let id = seats[0]["id"].clone();
    if let Some(coverage) = plan.get_mut("seat_coverage").and_then(Value::as_array_mut) {
        if let Some(index) = coverage.iter().position(|row| row["leg"] == old["id"]) {
            coverage[index]["leg"] = id;
            coverage[..=index].rotate_right(1);
        }
    }
}

/// Prefer the catalog review order within uninterrupted unwitnessed candidate groups.
fn apply_native_review_order(args: &Args, plan: &mut Value) -> Result<(), ToolError> {
    let explicit_helium = helium_pinned(args);
    if plan["review_order_protected"] == true
        || (!explicit_helium
            && kind(args) != Some("agy-cli")
            && (args.get("leg").is_some() || args.get("model").is_some()))
    {
        return Ok(());
    }
    let Some(legs) = plan.get_mut("legs").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let rank = |leg: &Value| {
        if crate::muse::is_muse(leg) {
            return crate::review_order_catalog::preferred_review_rank("opencode-go-muse-ember");
        }
        leg["id"].as_str().map_or(
            usize::MAX,
            crate::review_order_catalog::preferred_review_rank,
        )
    };
    if explicit_helium && !legs.iter().any(|leg| leg["id"] == HELIUM_ID) {
        return Err(parameter("Helium is not admitted on this review route"));
    }
    if !legs.iter().any(|leg| rank(leg) != usize::MAX) {
        return Ok(());
    }
    let original_first = legs.first().map(|leg| leg["id"].clone());
    for group in legs.split_mut(witnessed_leg) {
        group.sort_by_key(rank);
    }
    for leg in legs.iter_mut().filter(|leg| rank(leg) != usize::MAX) {
        if let Some(effort) = leg["id"]
            .as_str()
            .and_then(pg_worker_core::review_split::review_retry_slot)
            .and_then(|seat| seat.effort)
        {
            leg["effort"] = json!(effort);
        }
    }
    let single_pin = explicit_helium
        && legs[0]["id"] == HELIUM_ID
        && args.get("no_fallthrough") == Some(&Value::Bool(true));
    if single_pin {
        legs.truncate(1);
    }
    let first = legs[0].clone();
    let smart: Vec<_> = legs
        .iter()
        .filter(|leg| rank(leg) != usize::MAX)
        .map(|leg| leg["id"].clone())
        .collect();
    let selected_preferred = rank(&first) != usize::MAX;
    let changed = original_first.as_ref() != Some(&first["id"]);
    if changed || selected_preferred {
        bind_first(plan, first.clone());
    }
    if selected_preferred
        && !preserve_order(args, plan)
        && (plan["smart_review_candidates"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty())
            || plan["reasons"]
                .as_array()
                .is_some_and(|tags| tags.iter().any(|tag| tag == "smart_review_weak_pair")))
    {
        let mut tags = plan["reasons"].as_array().cloned().unwrap_or_default();
        tags.retain(|tag| tag != "smart_review_weak_pair");
        if !tags
            .iter()
            .any(|tag| tag == "smart_review_seat" || tag == "smart_review_muse_seat")
        {
            tags.push(json!("smart_review_seat"));
        }
        plan["reasons"] = json!(tags);
        plan["smart_review_candidates"] = json!(smart);
        keep_first_seat(plan, &first);
    } else if single_pin {
        keep_first_seat(plan, &first);
    }
    Ok(())
}

fn keep_first_seat(plan: &mut Value, first: &Value) {
    plan["review_seats"] = json!([first]);
    if let Some(coverage) = plan.get_mut("seat_coverage").and_then(Value::as_array_mut) {
        coverage.truncate(1);
        if let Some(row) = coverage.first_mut() {
            row["leg"] = first["id"].clone();
        }
    }
}

/// Keep the frozen launch adapter on its registered AGY template.
pub(crate) fn legacy_helium_launch(request: &mut Value) -> bool {
    if request["role"] != "review" || request["leg"]["id"] != HELIUM_ID {
        return false;
    }
    request["leg"]["id"] = json!(LEGACY_ID);
    request["leg"]["model"] = json!(LEGACY_MODEL);
    true
}

/// Quota results must book the same AGY slot the frozen planner reads.
pub(super) fn adapter_quota_model(leg: &Value) -> Option<&str> {
    let model = leg["model"].as_str()?;
    Some(if leg["harness"] == "agy" && model == HELIUM_MODEL {
        LEGACY_MODEL
    } else {
        model
    })
}

/// Bind the admitted model to the AGY command without changing its sandbox or prompt.
pub(crate) fn bind_helium_argv(argv: &mut [String]) -> Result<(), ToolError> {
    let model = argv
        .windows(2)
        .position(|pair| pair[0] == "--model" && pair[1] == LEGACY_MODEL)
        .ok_or_else(|| parameter("Helium review template did not supply the expected AGY model"))?;
    argv[model + 1] = HELIUM_MODEL.into();
    Ok(())
}

/// Expose the native Helium review reference through the adapter catalog.
pub(crate) fn helium_catalog_leg(
    rows: &[crate::leg_ref::LegRef],
) -> Option<crate::leg_ref::LegRef> {
    rows.iter()
        .any(|row| row.id == LEGACY_ID && row.roles.iter().any(|role| role == "review"))
        .then(|| crate::leg_ref::LegRef {
            id: HELIUM_ID.into(),
            model: HELIUM_MODEL.into(),
            roles: vec!["review".into()],
        })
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
#[path = "review_route_tests.rs"]
mod tests;
