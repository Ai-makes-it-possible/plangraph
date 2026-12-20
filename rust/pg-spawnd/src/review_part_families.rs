//! Run independent family slots through the ordinary spawner and the part executor.
use crate::{
    errors::ToolError,
    placement::{parameter, Args},
    runs::Runs,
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
    let seat_plans = crate::seat_fallback::seat_plans(route).map_err(|error| {
        parameter(format!(
            "verdict=MISSING second family: {}",
            error.into_error_data().message
        ))
    })?;
    let (primary, spares) = seat_plans.split_at(core::REQUIRED_SEATS);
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
    let launch = |route: &Value, scopes: &crate::review_part_scope::ScopePlan| {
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
    if fallback {
        for route in spares {
            if groups
                .iter()
                .any(|group| group["verdict"] == "REQUEST_CHANGES")
            {
                break;
            }
            scopes.covered = covered_parts(state, &groups, scopes.plan.manifest.parts.len());
            if scopes.covered.len() == scopes.plan.manifest.parts.len() {
                break;
            }
            groups.push(launch(route, &scopes)?);
        }
    }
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
            .unwrap_or("review_parts_incomplete")
    });
    result["manifest"] = manifest;
    result["family_groups"] = Value::Array(groups);
    result["seats"] = Value::Array(seats);
    result["reused"] = Value::Array(reused);
    result["reuse_manifest"] = prior_manifest;
    if args.get("dry_run") == Some(&json!(true)) {
        result["status"] = json!("dry_run");
        result["verdict"] = Value::Null;
        result["reason"] = Value::Null;
        return Ok(result);
    }
    let writers: Vec<_> = args
        .get("writer_families")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let groups = result["family_groups"]
        .as_array()
        .expect("split family groups");
    let verdict = joined_verdict(&result, groups, &head, &writers).map_err(parameter)?;
    save_join_history(state, &mut result, &head, verdict)?;
    if verdict == core::SeatVerdict::Pass.as_str() {
        core::publish_review_join(state, &result, &head, &writers).map_err(parameter)?;
        crate::review_part_keeper::publish_anchor(state, &result)?;
        crate::review_part_shadow::start(state, args, host, runs, route, &result);
    }
    Ok(result)
}

/// Validate a joined review while retaining an all-NOREVIEW outcome in history.
fn joined_verdict(
    result: &Value,
    groups: &[Value],
    head: &str,
    writers: &[String],
) -> Result<&'static str, String> {
    use pg_worker_core::review_split::validate_review_join;
    if groups.iter().all(|group| group["verdict"] == "NOREVIEW") {
        return Ok("NOREVIEW");
    }
    validate_review_join(result, head, writers).map(|verdict| verdict.as_str())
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

/// Scopes with two distinct usable or running witnesses need no spare.
fn covered_parts(
    state: &Path,
    groups: &[Value],
    total: usize,
) -> std::collections::BTreeSet<usize> {
    use crate::review_split::{seat_verdict, SeatVerdict};
    use pg_worker_core::review_split::{required_review_leg, REQUIRED_SEATS};
    use std::collections::{BTreeMap, BTreeSet};
    let mut families = BTreeMap::<_, BTreeSet<_>>::new();
    for seat in groups
        .iter()
        .flat_map(|group| group["seats"].as_array().into_iter().flatten())
    {
        if !matches!(
            seat_verdict(state, seat),
            Some(SeatVerdict::Pass | SeatVerdict::Pending)
        ) {
            continue;
        }
        if let Some((index, leg)) = seat["review_group"]["index"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .and_then(|value| value.checked_sub(1))
            .filter(|index| *index < total)
            .zip(
                seat["chosen_leg"]["id"]
                    .as_str()
                    .and_then(required_review_leg),
            )
        {
            families.entry(index).or_default().insert(leg.family);
        }
    }
    families
        .into_iter()
        .filter_map(|(index, families)| (families.len() >= REQUIRED_SEATS).then_some(index))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixround_all_no_review_families_produce_no_joined_approval() {
        let mut groups = [json!({"verdict":"NOREVIEW"}), json!({"verdict":"NOREVIEW"})];
        let head = "a".repeat(40);
        assert_eq!(
            joined_verdict(&Value::Null, &groups, &head, &[]).unwrap(),
            "NOREVIEW"
        );
        groups[1]["verdict"] = json!("PASS");
        assert!(joined_verdict(&Value::Null, &groups, &head, &[]).is_err());
    }
}
