//! Muse leg ordering and required review seats.
use super::{is_muse, leg, LEG};
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
};
use serde_json::{json, Value};
use std::path::Path;

/// Whether the request explicitly selects the registered Muse CLI leg.
pub(crate) fn pinned(args: &Args) -> bool {
    args.get("leg") == Some(&LEG["id"])
        || (args.get("leg").is_none() && args.get("model") == Some(&LEG["model"]))
}

/// Add the host-local leg while keeping the legacy route's other seats and order.
pub(crate) fn extend_route(plan: &mut Value, args: &Args, installed: bool) {
    let role = args
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("implement");
    let selected = pinned(args);
    if !LEG["roles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == role)
        || (!selected && (args.contains_key("leg") || args.contains_key("model")))
    {
        return;
    }
    let card = &args["card"];
    let excluded = args
        .get("writer_families")
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .chain(args.get("review_of"))
        .chain(
            plan["seat_coverage"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|seat| seat["covers"].as_array())
                .flatten(),
        )
        .filter_map(Value::as_str)
        .any(|family| family.eq_ignore_ascii_case("muse") || family.eq_ignore_ascii_case("meta"));
    let reason = if !installed {
        "client_missing"
    } else if role == "review" && excluded {
        "excluded_family"
    } else if role == "review" && (card["review_parts"] == true || card["witness_required"] == true)
    {
        "gateway_witness_required"
    } else if card["privacy"] == "sensitive"
        || card["privacy_sensitive"] == true
        || card["risk_tags"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|tag| tag == "auth" || tag == "secrets")
    {
        "sensitive_material"
    } else if args.get("require_bench") == Some(&json!(true)) {
        "benchmark_unmeasured"
    } else if card["estimate_tokens"].as_u64() > LEG["max_request_tokens"].as_u64() {
        "max_request_tokens"
    } else {
        ""
    };
    if !reason.is_empty() {
        if plan["skipped"].is_null() {
            plan["skipped"] = json!([]);
        }
        if let Some(skips) = plan["skipped"].as_array_mut() {
            skips.push(json!({"leg":LEG["id"],"reason":reason}));
        }
        return;
    }
    let before = |id: &Value| LEG["before"].as_array().unwrap().contains(id);
    let Some(legs) = plan["legs"].as_array_mut() else {
        return;
    };
    let index = legs
        .iter()
        .position(|leg| before(&leg["id"]))
        .unwrap_or_else(|| {
            if role == "review" {
                legs.iter()
                    .position(|leg| leg["family"] == "subq")
                    .unwrap_or(legs.len())
            } else {
                legs.len()
            }
        });
    if selected {
        legs.insert(0, leg().clone());
        if args.get("no_fallthrough") == Some(&json!(true)) {
            legs.truncate(1);
        }
    } else {
        legs.insert(index, leg().clone());
    }
    plan["first_leg"] = plan["legs"][0].clone();
    if role != "review" || selected {
        plan["error"] = Value::Null;
    }
    if role == "review" {
        replace_seat(plan, before);
        if card["required_review_pair"] == true {
            require_pair(plan, args);
        }
    }
}

/// Preserve the required Muse and SubQ coverage, with the existing DeepSeek quota substitute.
fn require_pair(plan: &mut Value, args: &Args) {
    let legs = plan["legs"].as_array().unwrap();
    let muse = legs.iter().find(|candidate| is_muse(candidate)).unwrap();
    let subq_blocked = plan["skipped"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|skip| {
            skip["leg"] == "opencode-go-subq-savant"
                && skip["reason"].as_str().is_some_and(|reason| {
                    ["limit", "quota", "cap", "timeout", "timed out"]
                        .iter()
                        .any(|marker| reason.contains(marker))
                })
        });
    let second = legs
        .iter()
        .find(|leg| leg["id"] == "opencode-go-subq-savant")
        .or_else(|| {
            subq_blocked
                .then(|| {
                    legs.iter()
                        .find(|leg| leg["id"] == "opencode-go-deepseek-v4-flash")
                })
                .flatten()
        });
    let seats: Vec<_> = std::iter::once(muse).chain(second).cloned().collect();
    let coverage: Vec<_> = seats
        .iter()
        .map(|seat| json!({"leg":seat["id"],"covers":args.get("writer_families")}))
        .collect();
    plan["first_leg"] = seats[0].clone();
    plan["legs"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|candidate| !is_muse(candidate));
    plan["review_seats"] = json!(seats);
    plan["seat_coverage"] = json!(coverage);
    plan["smart_review_candidates"] = Value::Null;
    if seats.len() < 2 {
        plan["error"] = json!("verdict=MISSING second family");
    } else {
        plan["error"] = Value::Null;
    }
}

/// Keep the coverage and smart-seat admission metadata attached to the selected seat.
fn replace_seat(plan: &mut Value, before: impl Fn(&Value) -> bool) {
    if let Some(seats) = plan["review_seats"].as_array_mut() {
        if let Some(seat) = seats.iter_mut().find(|seat| before(&seat["id"])) {
            *seat = leg().clone();
        } else if seats.is_empty() {
            seats.push(leg().clone());
        }
    }
    for coverage in plan["seat_coverage"].as_array_mut().into_iter().flatten() {
        if before(&coverage["leg"]) {
            coverage["leg"] = LEG["id"].clone();
        }
    }
    if let Some(smart) = plan["smart_review_candidates"].as_array_mut() {
        if let Some(index) = smart.iter().position(before) {
            smart.insert(index, LEG["id"].clone());
        }
    }
    if let Some(bounds) = plan["seat_admission"]["legs"].as_object_mut() {
        if let Some(limit) = bounds.get("opencode-go-muse-ember").cloned() {
            bounds.insert(LEG["id"].as_str().unwrap().into(), limit);
        }
    }
}

/// Launch the routed pair on the local supervisor, bounding each slot to its own family.
pub(crate) fn dispatch_seats(
    state: &Path,
    args: &Args,
    host: &str,
    runs: &crate::runs::Runs,
    route: &Value,
) -> Result<Value, ToolError> {
    let seats = route["review_seats"]
        .as_array()
        .ok_or_else(|| parameter("review route has no seats"))?;
    if !seats.iter().any(is_muse) || seats.len() < 2 || !route["error"].is_null() {
        return Err(parameter(
            "verdict=MISSING second family on the Muse review route",
        ));
    }
    let routed = route["legs"]
        .as_array()
        .ok_or_else(|| parameter("review route has no legs"))?;
    let dry = args.get("dry_run") == Some(&json!(true));
    let reservations = seats
        .iter()
        .map(|seat| {
            if dry {
                Ok(None)
            } else {
                crate::seat_admission::reserve_now(state, seat, &route["seat_admission"])
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let records = std::thread::scope(|scope| {
        let pending: Vec<_> = seats
            .iter()
            .zip(&reservations)
            .map(|(seat, reservation)| {
                let mut route = route.clone();
                route["first_leg"] = seat.clone();
                route["smart_review_candidates"] = Value::Null;
                let mut legs = vec![seat];
                legs.extend(routed.iter().filter(|candidate| {
                    candidate["id"] != seat["id"]
                        && (candidate["family"] == seat["family"]
                            || (is_muse(seat)
                                && LEG["before"].as_array().unwrap().contains(&candidate["id"])))
                }));
                route["legs"] = json!(legs);
                let mut seat_args = args.clone();
                if let Some(slot) = reservation {
                    seat_args.insert(
                        crate::seat_admission::TOKEN_FIELD.into(),
                        json!(slot.token()),
                    );
                }
                scope.spawn(move || runs.spawn(state, &seat_args, host, json!("review"), route))
            })
            .collect();
        pending
            .into_iter()
            .map(|seat| {
                seat.join()
                    .map_err(|_| parameter("review seat dispatch failed"))?
            })
            .collect::<Result<Vec<_>, _>>()
    })?;
    let id = pg_worker_core::run::record::new_run_id();
    let group = format!("seats-{}", &id["run-".len()..]);
    if records.iter().any(|record| !record["run_id"].is_string()) {
        return Err(parameter(
            "native Muse seats require individual review run receipts",
        ));
    }
    let status = if dry {
        "dry_run"
    } else if records.iter().all(|record| record["status"] == "completed") {
        "completed"
    } else if records.iter().any(|record| !crate::runs::terminal(record)) {
        "running"
    } else {
        "failed"
    };
    let envelope = json!({"seat_group":group,"seats":records,"status":status});
    crate::review_split::save_seat_group(state, &envelope)?;
    Ok(envelope)
}
