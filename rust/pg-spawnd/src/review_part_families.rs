//! Run independent family slots through the ordinary spawner and the part executor.
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
    review_part_scope::ScopePlan,
    review_split::SeatVerdict,
    runs::Runs,
};
use pg_worker_core::review_split::{
    evaluate_review_join, ReviewJoin, ReviewManifest, REQUIRED_SEATS,
};
use serde_json::{json, Value};
use std::path::Path;

/// Start the required family slots together, carrying each executor receipt intact.
pub(crate) fn dispatch(
    state: &Path,
    args: &Args,
    host: &str,
    runs: &Runs,
    route: &Value,
) -> Result<Value, ToolError> {
    use pg_worker_core::review_split as core;
    let deadline = std::time::Instant::now() + crate::runs::wait_duration(args.get("wait_seconds"));
    let seat_plans = match ordered_seat_plans(
        route,
        args["card"].get("native_writer_review_order"),
        &|| pg_worker_core::writer_families::python_command(None),
    ) {
        Ok(plans) => plans,
        Err(error) => {
            let error = error.into_error_data();
            if error.message.starts_with("seat_fallback_unavailable:") {
                return Ok(split_route_wait(&error.message, &route["skipped"]));
            }
            return Err(parameter(error.message));
        }
    };
    let (primary, spares) = seat_plans.split_at(REQUIRED_SEATS);
    let dry = args.get("dry_run") == Some(&json!(true));
    let fallback = !dry && args.get("no_fallthrough") != Some(&json!(true));
    let legs: Vec<_> = seat_plans
        .iter()
        .take(if fallback {
            seat_plans.len()
        } else {
            primary.len()
        })
        .map(|plan| plan["first_leg"].clone())
        .collect();
    let mut scopes = crate::review_part_scope::joint_plan(args, &legs)?;
    let mut prior_manifest = Value::Null;
    let cwd = args["card"]["review_checkout"]
        .as_str()
        .map(Path::new)
        .filter(|cwd| cwd.is_absolute())
        .ok_or_else(|| parameter("split review requires a checkout"))?;
    if crate::cli_review::git(cwd, &["rev-parse", "HEAD"])? != scopes.plan.manifest.head
        || !crate::cli_review::git(cwd, &["status", "--porcelain", "--untracked-files=no"])?
            .is_empty()
    {
        return Err(parameter("split review checkout does not match its head"));
    }
    let credit = (!dry).then(|| crate::review_part_credit::admit(args, cwd, &scopes.plan));
    if let Some(previous) = args["card"]["review_previous_head"]
        .as_str()
        .filter(|head| pg_worker_core::lane_delete::valid_sha(head))
    {
        if crate::cli_review::git(
            cwd,
            &[
                "merge-base",
                "--is-ancestor",
                previous,
                &scopes.plan.manifest.head,
            ],
        )
        .is_ok()
        {
            if let Some(mut history) =
                core::read_review_history(state, previous).map_err(parameter)?
            {
                scopes.reused = core::reusable_part_receipts(&scopes.plan.manifest, &history);
                if !scopes.reused.is_empty() {
                    prior_manifest = history["manifest"].take();
                }
            }
        }
    }
    let launch = |route: &Value, scopes: &ScopePlan| {
        let mut args = args.clone();
        args.insert(
            "wait_seconds".into(),
            json!(deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_secs_f64()),
        );
        crate::review_part_executor::run(
            runs,
            state,
            &args,
            host,
            &json!("review"),
            route,
            &route["first_leg"],
            cwd,
            dry,
            scopes,
            &mut |state, request| {
                crate::launch::LaunchAdapter::from_env().request_for_launch(
                    state,
                    request,
                    std::time::Duration::from_secs(30),
                )
            },
        )
    };
    let mut groups = std::thread::scope(|thread| {
        let scopes = &scopes;
        let handles: Vec<_> = primary
            .iter()
            .map(|route| thread.spawn(move || launch(route, scopes)))
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .map_err(|_| parameter("review family dispatcher failed"))?
            })
            .collect::<Result<Vec<_>, _>>()
    })?;
    let writers: Vec<_> = args
        .get("writer_families")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let stopped =
        crate::review_part_executor::stop::Stopped::of(state, args, &scopes.plan.manifest.digest());
    let spare_refusals = if fallback {
        fill_uncovered(
            state,
            spares,
            &mut groups,
            &mut scopes,
            &prior_manifest,
            &writers,
            launch,
        )?
    } else {
        Vec::new()
    };
    let verdict = if dry {
        None
    } else {
        refresh_seats(state, &mut groups);
        let review = evaluate_groups(&scopes.plan.manifest, &groups, &prior_manifest, &writers)
            .map_err(parameter)?;
        Some(review)
    };
    let head = scopes.plan.manifest.head.clone();
    drop(scopes);
    let manifest = groups[0]["manifest"].take();
    if !manifest.is_object()
        || groups
            .iter()
            .skip(1)
            .any(|group| group["manifest"] != manifest)
    {
        return Err(parameter("review families returned different manifests"));
    }
    let mut seats = Vec::new();
    let mut reused = Vec::new();
    for group in &mut groups {
        let details = group.as_object_mut().expect("part group is an object");
        details.remove("manifest");
        if let Some(Value::Array(mut records)) = details.remove("seats") {
            seats.append(&mut records);
        }
        if let Some(Value::Array(mut witnesses)) = details.remove("reused") {
            reused.append(&mut witnesses);
        }
    }
    let mut result = json!({
        "seat_group": groups[0]["seat_group"],
        "manifest_digest":groups[0]["manifest_digest"],
        "receipt_run_id":seats.iter().find(|seat| seat["review_group"]["name"] == "integration").map(|seat| &seat["run_id"]),
        "status":"failed", "passed":false, "verdict":"FAIL",
        "reason":groups.iter().filter(|group| group["incomplete"] == true)
            .filter_map(|group| group["reason"].as_str())
            .find(|reason| *reason != "review_parts_incomplete")
            .or_else(|| spare_refusals.first().and_then(|skip| skip["reason"].as_str()))
            .unwrap_or("review_parts_incomplete")
    });
    result["manifest"] = manifest;
    result["family_groups"] = Value::Array(groups);
    if !spare_refusals.is_empty() {
        result["spare_refusals"] = Value::Array(spare_refusals);
    }
    result["seats"] = Value::Array(seats);
    result["reused"] = Value::Array(reused);
    result["reuse_manifest"] = prior_manifest;
    let Some(review) = verdict else {
        result["status"] = json!("dry_run");
        result["verdict"] = Value::Null;
        result["reason"] = Value::Null;
        return Ok(result);
    };
    let mut verdict = joined_verdict(&review);
    // One group's stop ends the whole review: it cannot pass, whatever seats it holds.
    let ended = stopped.reason().or_else(|| {
        let groups = result["family_groups"].as_array()?;
        let found = groups.iter().find_map(|group| group["stopped"].as_str());
        found.map(str::to_owned)
    });
    if let Some(reason) = &ended {
        if verdict != core::SeatVerdict::RequestChanges.as_str() {
            verdict = core::SeatVerdict::Fail.as_str();
        }
        result["stopped"] = json!(reason);
        result["reason"] = json!(reason);
    }
    let omitted = verdict == core::SeatVerdict::Pass.as_str()
        && !split_dispositions_complete(args, &result, &review);
    if omitted {
        verdict = core::SeatVerdict::RequestChanges.as_str();
        result["reason"] = json!("earlier review findings still require dispositions");
    }
    save_join_history(state, &mut result, &head, verdict)?;
    let credit = credit.filter(|_| ended.is_none() && !omitted);
    match credit {
        Some(Ok(Some(admission))) => {
            if let Err(error) =
                crate::review_part_credit::publish(state, admission, &mut result, &review.delivered)
            {
                result["part_credit_gap"] = json!(error);
            }
        }
        Some(Err(error)) => result["part_credit_gap"] = json!(error),
        _ => {}
    }
    if result.get("part_credit_history").is_some() || result.get("part_credit_gap").is_some() {
        save_join_history(state, &mut result, &head, verdict)?;
    }
    if verdict == core::SeatVerdict::Pass.as_str() {
        core::publish_review_join(state, &result, &head, &writers).map_err(parameter)?;
        crate::review_part_keeper::publish_anchor(state, &result)?;
        crate::review_part_shadow::start(state, args, host, runs, route, &result);
    }
    Ok(result)
}

/// Report prelaunch capacity with the planner's per-leg causes intact.
pub(crate) fn split_route_wait(reason: &str, skipped: &Value) -> Value {
    use pg_worker_core::batch_steps::{ReviewRouteCause, ReviewRouteKind, ReviewRouteStage};
    let mut cause = ReviewRouteCause::new(
        ReviewRouteKind::Policy,
        ReviewRouteStage::SplitDispatch,
        "required_review_family_unavailable",
    );
    cause.reasons = skipped
        .as_array()
        .cloned()
        .filter(|rows| !rows.is_empty())
        .unwrap_or_else(|| vec![json!({"reason":reason})]);
    json!({"status":"review_route_refusal","cause":cause})
}

/// Only fresh seats accepted into the current split matrix can dispose of earlier findings.
fn split_dispositions_complete(args: &Args, result: &Value, review: &ReviewJoin) -> bool {
    let required = args["card"]["review_disposition_count"]
        .as_u64()
        .unwrap_or(0);
    if required == 0 {
        return true;
    }
    let addressed: std::collections::BTreeSet<_> = result["seats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|seat| {
            seat["run_id"]
                .as_str()
                .is_some_and(|id| review.delivered.contains_key(id))
        })
        .filter_map(pg_worker_core::review_text::record_answer)
        .flat_map(|answer| {
            crate::native_writer_host::finding_dispositions(&answer).collect::<Vec<_>>()
        })
        .collect();
    (1..=required as usize).all(|number| addressed.contains(&number))
}

/// Project the chain onto admitted repository-capable legs for both preview and execution.
fn ordered_seat_plans(
    route: &Value,
    order: Option<&Value>,
    python: &dyn Fn() -> std::process::Command,
) -> Result<Vec<Value>, ToolError> {
    let mut tools_route = route.clone();
    tools_route["legs"] = json!(route["legs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|leg| leg["tool_mode"] == "tools")
        .collect::<Vec<_>>());
    let mut seat_plans = crate::seat_fallback::seat_plans(&tools_route)?;
    // Only the existing qualified chain can produce a joined split receipt.
    if let Some(order) = order {
        let order: Vec<String> = serde_json::from_value(order.clone())
            .map_err(|_| parameter("invalid native writer review order"))?;
        let names = seat_plans
            .iter()
            .filter_map(|plan| plan["first_leg"]["family"].as_str())
            .chain(order.iter().map(|name| name.trim()))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let families =
            pg_worker_core::writer_families::keeper_families(&names, python).map_err(parameter)?;
        seat_plans.sort_by_key(|plan| {
            crate::cli_review::reader_rank(&order, &plan["first_leg"], &families)
        });
    }
    Ok(seat_plans)
}

/// Fill remaining scopes in route order while retaining finished groups and spare refusals.
fn fill_uncovered(
    state: &Path,
    spares: &[Value],
    groups: &mut Vec<Value>,
    scopes: &mut ScopePlan,
    prior: &Value,
    writers: &[String],
    mut launch: impl FnMut(&Value, &ScopePlan) -> Result<Value, ToolError>,
) -> Result<Vec<Value>, ToolError> {
    let mut refused = Vec::new();
    for route in spares {
        if groups.iter().any(|group| group["stopped"].is_string()) {
            break;
        }
        refresh_seats(state, groups);
        let review =
            evaluate_groups(&scopes.plan.manifest, groups, prior, writers).map_err(parameter)?;
        if matches!(
            review.verdict,
            SeatVerdict::Fail | SeatVerdict::RequestChanges
        ) {
            break;
        }
        scopes.covered = review.covered;
        scopes.spare = true;
        // With no uncovered scopes the executor only reloads attempts from earlier calls.
        match launch(route, scopes) {
            Ok(Value::Null) => {}
            Ok(mut group) => {
                if let Some(Value::Array(mut refusals)) = group
                    .as_object_mut()
                    .and_then(|details| details.remove("spare_refusals"))
                {
                    refused.append(&mut refusals);
                }
                groups.push(group);
            }
            Err(error) if crate::seat_fallback::is_unavailable(&error) => {
                refused.push(crate::spawn::route_skip(
                    &route["first_leg"]["id"],
                    &error.into_error_data().message,
                    Value::Null,
                ))
            }
            Err(error) => return Err(error),
        }
    }
    Ok(refused)
}

/// Refresh outstanding seats and keep each completed answer in the transport.
fn refresh_seats(state: &Path, groups: &mut [Value]) {
    for seat in groups
        .iter_mut()
        .filter_map(|group| group["seats"].as_array_mut())
        .flatten()
    {
        if seat["status"]
            .as_str()
            .is_some_and(pg_worker_core::review_completion::live)
        {
            if let Some(record) = seat["run_id"]
                .as_str()
                .and_then(|id| crate::records::read_local_record(state, id).ok())
            {
                *seat = record;
            }
        }
        crate::result_owner::hydrate_join(state, seat);
    }
}

/// Evaluate the same bound votes before each spare and before publishing the joined receipt.
fn evaluate_groups(
    manifest: &ReviewManifest,
    groups: &[Value],
    prior: &Value,
    writers: &[String],
) -> Result<ReviewJoin, String> {
    let records = groups
        .iter()
        .flat_map(|group| group["seats"].as_array().into_iter().flatten());
    let reused = groups
        .iter()
        .flat_map(|group| group["reused"].as_array().into_iter().flatten());
    evaluate_review_join(manifest, &manifest.head, writers, records, reused, prior)
}

/// Distinguish an all-NOREVIEW result from an incomplete review with usable evidence.
fn joined_verdict(review: &ReviewJoin) -> &'static str {
    if review.has_review {
        review.verdict.as_str()
    } else {
        "NOREVIEW"
    }
}

/// Persist the final status of the joined review before publishing any approval.
fn save_join_history(
    state: &Path,
    result: &mut Value,
    head: &str,
    verdict: &str,
) -> Result<(), ToolError> {
    result["verdict"] = json!(verdict);
    if verdict == pg_worker_core::review_split::SeatVerdict::Pass.as_str() {
        result["status"] = json!("completed");
        result["passed"] = json!(true);
        result["reason"] = Value::Null;
    }
    pg_worker_core::review_split::save_review_history(state, result, head).map_err(parameter)
}

#[test]
fn fix_bhxe_passing_join_persists_a_completed_history() {
    use pg_worker_core::review_split::{read_review_history, SeatVerdict};
    let state = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let mut result = json!({"status":"failed","passed":false,"reason":"review_parts_incomplete"});
    save_join_history(state.path(), &mut result, &head, SeatVerdict::Pass.as_str())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let history = read_review_history(state.path(), &head).unwrap().unwrap();
    assert_eq!(history["status"], "completed");
    assert_eq!(history["passed"], true);
    assert_eq!(history["verdict"], "PASS");
    assert!(history.get("reason").unwrap().is_null());
}

#[cfg(test)]
#[path = "review_part_families_tests.rs"]
mod tests;
