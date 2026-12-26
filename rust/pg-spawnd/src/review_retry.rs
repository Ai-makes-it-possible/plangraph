//! A bounded or refused review attempt may move to another eligible seat.
use crate::{launch::LaunchAdapter, placement::Args, review_part_executor::stop, runs};
use pg_worker_core::review_text::{answer_verdict, record_answer};
use pg_worker_core::run::{
    record::{new_job_id, RunRecord, Status},
    supervise::{FinishHook, RunSpec},
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, time::Duration};

/// Finish a review attempt, keeping its checkout through provenance and group cleanup.
#[allow(clippy::too_many_arguments)]
pub(crate) fn hook_with_group(
    args: Args,
    leg: Value,
    attempt: u32,
    checkout: Option<pg_worker_core::work_copies::Disposable>,
    allow_shas: BTreeSet<String>,
    group: Option<(usize, usize, Vec<String>)>,
    mut followup: Option<crate::seat_fallback::Followup>,
    gateway: Option<crate::gateway_witness::Attempt>,
) -> FinishHook {
    let finish = FinishHook::new(move |record, status| {
        let is_review = record.get("role").and_then(Value::as_str) == Some("review");
        let quota = if is_review {
            pg_worker_core::run::review_quota::reason(
                record
                    .get("stdout_tail")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                record
                    .get("stderr_tail")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            )
        } else {
            None
        };
        if let Some(reason) = quota
            .as_ref()
            .filter(|_| status != Status::Cancelled && record.get("survivors").is_none())
        {
            record.set("reason", json!(reason));
        }
        let weak = quota.is_none()
            && status == Status::Completed
            && is_review
            && !crate::cli_review::binding_completed(record)
            && weak_acceptance(record);
        // A model the provider deleted answers every later request the same way.
        let gone = is_review
            && status == Status::Failed
            && !crate::cli_review::binding_completed(record)
            && {
                let state = state_of(record).to_owned();
                stop::refuse_gone(&state, stop::writer(&args), record, &leg)
            };
        let status = if weak {
            record.set("verdict", json!("no_verdict"));
            record.set("review_status", json!("no_verdict"));
            record.set("reason", json!("no_verdict: files_read_missing"));
            record.set("exit_code", json!(6));
            Status::Failed
        } else {
            status
        };
        runs::finish_with_allowlist(
            record,
            status,
            &leg,
            attempt,
            &allow_shas,
            args.get("card").unwrap_or(&Value::Null),
            gateway.as_ref(),
        );
        let transport = quota.is_none()
            && is_review
            && record.get("review_result") != Some(&json!("verdict"))
            && ["stdout_tail", "stderr_tail", "reason"]
                .into_iter()
                .filter_map(|field| record.get(field).and_then(Value::as_str))
                .any(pg_worker_core::review_run::transport_interrupted);
        let missing_review = is_review
            && !crate::cli_review::binding_completed(record)
            && ((status == Status::Completed
                && record.get("review_result") != Some(&json!("verdict")))
                || ordinary_no_verdict_exit(record, status));
        if missing_review {
            record.set("review_status", json!("no_verdict"));
            if !gone {
                record.set(
                    "reason",
                    json!("no_verdict: review did not return a verdict"),
                );
            }
            record.set("exit_code", json!(6));
            record.set("chosen_leg", Value::Null);
        }
        let exhausted = bounded_review_stop(record, status);
        if exhausted {
            let mut attempts = record.get("attempts").cloned().unwrap_or_default();
            if let Some(row) = attempts
                .as_array_mut()
                .and_then(|rows| rows.get_mut(attempt as usize - 1))
            {
                row["bounded_review_stop"] = json!(true);
                record.set("attempts", attempts);
            }
        }
        let start_failed =
            attempt > 1 && followup.is_some() && harness_start_failed(record, status);
        let can_start = !crate::cli_review::binding_completed(record)
            && status != Status::Cancelled
            && record.status().is_some_and(|status| !status.is_terminal())
            && !record.path().with_file_name("cancelled").exists()
            && record.get("survivors").is_none()
            && status != Status::DryRun;
        // A gone model answers a second request the same way, whatever else the attempt printed.
        if can_start && transport && !gone {
            if let Some(spec) = retry_transport(record, &args, &leg, attempt, &group, &mut followup)
            {
                return Some(spec);
            }
        }
        let may_retry = can_start
            && args.get("no_fallthrough") != Some(&json!(true))
            && (quota.is_some()
                || gone
                || weak
                || missing_review
                || exhausted
                || start_failed
                || transport);
        if may_retry {
            if let Some(next) = next(record, args.clone(), &leg, attempt, group, &mut followup) {
                return Some(next);
            }
            if !record.path().with_file_name("cancelled").exists() {
                if let Some(pair) = followup {
                    match pair.start(state_of(record), &args, &record.to_value()) {
                        Ok(group) => record.set("seat_fallback", group),
                        Err(error) => record.set(
                            "seat_fallback",
                            json!({"status":"failed","error":error.into_error_data().message}),
                        ),
                    }
                }
            }
        }
        if (weak || missing_review) && !record.path().with_file_name("cancelled").exists() {
            let _ = record.transition(Status::Failed, pg_worker_core::run::finalize::now());
        }
        None
    });
    crate::cli_review::finish_checkout(finish, checkout)
}
fn ordinary_no_verdict_exit(record: &RunRecord, status: Status) -> bool {
    let Some(code @ 1..=123) = record.get("exit_code").and_then(Value::as_i64) else {
        return false;
    };
    // The finalizer names an ordinary blank-stderr exit. Keep named safety
    // stops, kill failures and actual dissent outside this blank-exit path.
    let value = record.to_value();
    status == Status::Failed
        && record.get("reason") == Some(&json!(format!("harness exit {code}")))
        && matches!(
            record.get("review_result").and_then(Value::as_str),
            Some("missing_verdict" | "empty_reply")
        )
        && record_answer(&value)
            .and_then(|answer| answer_verdict(&value, &answer))
            .is_none()
}

fn bounded_review_stop(record: &RunRecord, status: Status) -> bool {
    let value = record.to_value();
    if value["role"] != "review"
        || !matches!(status, Status::Failed | Status::Timeout | Status::Stalled)
    {
        return false;
    }
    let reason = value["reason"].as_str();
    if matches!(
        reason,
        Some(
            "kill_incomplete"
                | "cancelled"
                | "disk_run_stopped"
                | "model_refusal"
                | "git_config_mutated"
                | "reasoning_output_limit"
                | "tool_loop"
        )
    ) {
        return false;
    }
    let exhausted = matches!(status, Status::Timeout | Status::Stalled)
        || matches!(reason, Some("stalled" | "stuck"))
        || crate::review_health::timeout(&value);
    exhausted
        && !matches!(
            answer_verdict(
                &value,
                &crate::review_health::answer(state_of(record), &value)
            ),
            Some(
                pg_worker_core::review_split::SeatVerdict::RequestChanges
                    | pg_worker_core::review_split::SeatVerdict::Fail
            )
        )
}

fn harness_start_failed(record: &RunRecord, status: Status) -> bool {
    status == Status::Failed
        && matches!(
            record.get("reason").and_then(Value::as_str),
            Some("spawn failed: NotFound" | "spawn failed: PermissionDenied")
        )
}

fn weak_acceptance(record: &RunRecord) -> bool {
    use pg_worker_core::review_split::{has_files_read, SeatVerdict};
    let Some(state) = record
        .path()
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
    else {
        return false;
    };
    let value = record.to_value();
    crate::review_artifacts::review_text(state, &value).is_ok_and(|text| {
        answer_verdict(&value, &text) == Some(SeatVerdict::Pass) && !has_files_read(&text)
    })
}

/// Reuse the active seat reservation for a bounded same-leg transport retry.
fn retry_transport(
    record: &mut RunRecord,
    args: &Args,
    leg: &Value,
    attempt: u32,
    group: &Option<(usize, usize, Vec<String>)>,
    followup: &mut Option<crate::seat_fallback::Followup>,
) -> Option<RunSpec> {
    std::thread::sleep(transport_retry_delay(record.get("attempts"), &leg["id"])?);
    let prepared = prepare(
        record,
        args,
        leg,
        group.as_ref().map(|(i, t, p)| (*i, *t, p.as_slice())),
    )
    .ok()?;
    if record.path().with_file_name("cancelled").exists() {
        return None;
    }
    advance(
        record,
        args.clone(),
        leg,
        attempt,
        leg.clone(),
        prepared,
        group.clone(),
        None,
        followup,
        crate::checked_run_result::repository,
    )
    .ok()
}

/// The failed initial attempt and skipped legs do not spend a retry.
fn transport_retry_delay(attempts: Option<&Value>, leg_id: &Value) -> Option<Duration> {
    let retries = attempts
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row["leg"]["id"] == *leg_id && row["status"] != "skipped")
        .count()
        .saturating_sub(1);
    pg_worker_core::review_run::transport_backoff(retries)
}

fn next(
    record: &mut RunRecord,
    args: Args,
    previous: &Value,
    attempt: u32,
    group: Option<(usize, usize, Vec<String>)>,
    followup: &mut Option<crate::seat_fallback::Followup>,
) -> Option<RunSpec> {
    let value = record.to_value();
    let legs = value["plan"]["legs"].as_array()?;
    if !legs.iter().any(|leg| leg["id"] == previous["id"]) {
        return None;
    }
    let spent: BTreeSet<_> = value["attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["bounded_review_stop"] == true)
        .filter_map(|row| row["leg"]["family"].as_str())
        .collect();
    let refused = stop::refused_for(state_of(record), &args);
    for leg in pg_worker_core::review_run::fallback_legs(legs) {
        if leg["id"] == previous["id"]
            || leg["id"].as_str().is_some_and(|id| refused.contains(id))
            || leg["family"]
                .as_str()
                .is_some_and(|family| spent.contains(family))
        {
            continue;
        }
        if followup.is_some()
            && !crate::seat_fallback::smart_alternates(&value["plan"])
                .is_some_and(|ids| ids.contains(&leg["id"]))
        {
            continue;
        }
        // The routed plan and launch admission share the Python writer resolver.
        if record
            .get("attempts")
            .and_then(Value::as_array)
            .is_some_and(|attempts| attempts.iter().any(|a| a["leg"]["id"] == leg["id"]))
        {
            continue;
        }
        if record.path().with_file_name("cancelled").exists() {
            return None;
        }
        // A later leg with a seat bound takes a slot like any other seat; a full leg is skipped.
        let slot = match crate::seat_admission::reserve_now(
            state_of(record),
            leg,
            &value["plan"]["seat_admission"],
        ) {
            Ok(slot) => slot,
            Err(error) => {
                skip(record, leg, error.into_error_data().message);
                continue;
            }
        };
        match prepare(
            record,
            &args,
            leg,
            group.as_ref().map(|(i, t, p)| (*i, *t, p.as_slice())),
        ) {
            Ok(_) if record.path().with_file_name("cancelled").exists() => return None,
            Ok(prepared) => match advance(
                record,
                args.clone(),
                previous,
                attempt,
                leg.clone(),
                prepared,
                group.clone(),
                slot,
                followup,
                crate::checked_run_result::repository,
            ) {
                Ok(spec) => return Some(spec),
                Err(error) => skip(record, leg, error.into_error_data().message),
            },
            Err(error) => skip(record, leg, error.into_error_data().message),
        }
    }
    None
}
fn skip(record: &mut RunRecord, leg: &Value, reason: impl Into<String>) {
    let mut attempts = record.get("attempts").cloned().unwrap_or(json!([]));
    attempts
        .as_array_mut()
        .unwrap()
        .push(json!({"leg":leg,"status":"skipped","skip_reason":reason.into()}));
    record.set("attempts", attempts);
}
fn state_of(record: &RunRecord) -> &Path {
    record
        .path()
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .unwrap()
}
type Prepared = (
    String,
    crate::launch::PreparedLaunch,
    Option<crate::cli_review::Dispatch>,
    Option<Value>,
);
fn prepare(
    record: &RunRecord,
    args: &Args,
    leg: &Value,
    group: Option<(usize, usize, &[String])>,
) -> Result<Prepared, crate::errors::ToolError> {
    let value = record.to_value();
    let state = record
        .path()
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .unwrap();
    let run_id = value["run_id"].as_str().unwrap();
    let job_id = new_job_id();
    let checkout = if crate::placement::role_is_local_comparison(args) {
        crate::review_test_evidence::admit_local_scope(state, &args["card"])?;
        let diff = &args["card"]["diff_ref"];
        Some(crate::cli_review::disposable(
            Path::new(diff["repo"].as_str().unwrap()),
            diff["head"].as_str().unwrap(),
            Some(run_id),
        )?)
    } else {
        None
    };
    let cwd = if let Some(checkout) = &checkout {
        checkout.path().into()
    } else if crate::cli_review::eligible(leg) {
        crate::cli_review::cwd(args, value["cwd"].as_str().unwrap().into())?
    } else {
        value["cwd"].as_str().unwrap().into()
    };
    let mut request = json!({
            "run_id":run_id,"job_id":job_id,"role":"review","dry_run":false,"leg":leg,
            "writer_families":args.get("writer_families").cloned().unwrap_or(json!([])),
            "review_of":args.get("review_of"),
            "prompt":args["prompt"],"card":args["card"],"cwd":cwd,"state":state.to_string_lossy()
    });
    let mut launch = LaunchAdapter::from_env().request_for_launch(
        state,
        &mut request,
        Duration::from_secs(30),
    )?;
    if checkout
        .as_ref()
        .is_some_and(|checkout| checkout.path() != launch.spec.cwd)
    {
        return Err(crate::placement::parameter(
            "native review retry moved the disposable checkout",
        ));
    }
    launch.review_checkout = checkout;
    if let (Some(previous), Some(resolved)) = (
        value["head_sha"].as_str(),
        crate::launch::resolved_review_head(&request),
    ) {
        if previous != resolved {
            return Err(crate::placement::parameter(
                "review diff changed between attempts",
            ));
        }
    }
    let mut review =
        crate::prompt::prepare_launch_group(args, leg, &mut launch.spec, false, group)?;
    if launch.review_checkout.is_some() && review.is_none() {
        let diff = &args["card"]["diff_ref"];
        review = Some(crate::cli_review::Dispatch::with_remerge(
            &launch.spec.cwd,
            diff["head"].as_str().unwrap().into(),
            diff,
            args["card"]["native_review_remerge"] == true,
        )?);
    }
    crate::launch::verify_review_head(&request, review.as_ref())?;
    if let Some(dispatch) = &review {
        if value["head_sha"]
            .as_str()
            .is_some_and(|old| dispatch.head != old)
            || (!value["review_binding"].is_null()
                && dispatch.binding.as_ref() != Some(&value["review_binding"]))
        {
            return Err(crate::placement::parameter(
                "CLI review diff changed between attempts",
            ));
        }
    }
    Ok((
        job_id,
        launch,
        review,
        request.get("writer_families").cloned(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn advance(
    record: &mut RunRecord,
    args: Args,
    previous: &Value,
    attempt: u32,
    leg: Value,
    prepared: Prepared,
    group: Option<(usize, usize, Vec<String>)>,
    slot: Option<crate::seat_admission::Reservation>,
    followup: &mut Option<crate::seat_fallback::Followup>,
    resolve_repository: impl Fn(&Value, &Path) -> Option<String>,
) -> Result<RunSpec, crate::errors::ToolError> {
    let value = record.to_value();
    let state = record
        .path()
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .unwrap();
    let run_id = value["run_id"].as_str().unwrap();
    let (job_id, prepared_launch, review, writers) = prepared;
    let crate::launch::PreparedLaunch {
        spec: mut launch,
        cargo_target,
        review_checkout,
    } = prepared_launch;
    let mut metadata = json!({"cwd":launch.cwd});
    let mut plan = value["plan"].clone();
    if crate::seat_fallback::bind_coverage(&mut plan, &value["seat_group"], &leg)? {
        metadata["plan"] = plan;
    }
    if let Some(writers) = writers {
        metadata["given_writer_families"] = writers;
    }
    if let Some(review) = review {
        review.apply(&mut metadata);
    } else {
        metadata["review_binding"] = Value::Null;
        metadata["review_base"] = Value::Null;
    }
    let pre_isolate_cwd = if review_checkout.is_some() {
        runs::diff_repository(&args["card"]["diff_ref"], &launch.cwd)
    } else {
        launch.cwd.clone()
    };
    let mut candidate = value.clone();
    for (key, field) in metadata.as_object().unwrap() {
        candidate[key] = field.clone();
    }
    use crate::checked_run_result::{admit_with_repository, requires_checked, scope, REPOSITORY};
    let was_enrolled = requires_checked(&value);
    let is_scoped = scope(&candidate).is_some();
    if was_enrolled || is_scoped {
        let destination = resolve_repository(&args["card"], &pre_isolate_cwd);
        let same = if was_enrolled {
            value[REPOSITORY]
                .as_str()
                .is_some_and(|original| destination.as_deref() == Some(original))
        } else {
            value["cwd"]
                .as_str()
                .and_then(|cwd| resolve_repository(&Value::Null, Path::new(cwd)))
                == destination
        };
        if !same {
            return Err(crate::placement::parameter(
                "review repository changed between attempts",
            ));
        }
        if is_scoped {
            candidate["checked_review_gap"] = Value::Null;
            admit_with_repository(&mut candidate, &pre_isolate_cwd, || destination);
            for key in [REPOSITORY, "checked_review_paths", "checked_review_gap"] {
                metadata[key] = candidate[key].clone();
            }
        }
    }
    let checkout = crate::cli_review::use_checkout(
        &mut launch,
        &leg,
        metadata["head_sha"].as_str(),
        Some(run_id),
        review_checkout,
    )?;
    metadata["review_checkout"] = if checkout.is_some() {
        json!(launch.cwd)
    } else {
        Value::Null
    };
    let receipt = crate::review_check_receipt::Attempt {
        requested: args["card"].get("expected_test"),
        previous: Some(&value),
        head: metadata["head_sha"].as_str(),
        checkout: checkout
            .as_ref()
            .map(pg_worker_core::work_copies::Disposable::path),
        dry_run: false,
    }
    .admit()?;
    if let Some(receipt) = receipt {
        metadata["review_check_receipt"] = receipt;
    }
    let allow_shas = runs::allow_shas(
        &args,
        &launch,
        &pre_isolate_cwd,
        metadata["head_sha"].as_str(),
    );
    runs::store_prompt(
        state,
        run_id,
        &mut launch,
        &mut metadata,
        false,
        &allow_shas,
    )?;
    let gateway = crate::gateway_witness::prepare(&mut launch, &leg, run_id, &job_id);
    let log = record.path().with_file_name("live.log");
    let archive = record
        .path()
        .with_file_name(format!("live-attempt-{attempt}.log"));
    let archived = log.exists();
    if archived {
        std::fs::rename(&log, &archive).map_err(|_| {
            crate::errors::ToolError::Internal("could not archive review attempt log".into())
        })?;
    }
    clear_terminal_review(record);
    for (key, val) in metadata.as_object().unwrap() {
        record.set(key, val.clone());
    }
    // The attempt's slot rides on the record, so the leg it now runs on counts it once.
    if let Some(slot) = &slot {
        record.set(crate::seat_admission::TOKEN_FIELD, json!(slot.token()));
    }
    let mut attempts = value["attempts"].as_array().unwrap().clone();
    attempts.push(json!({"leg":leg,"status":"running"}));
    let next_attempt = attempts.len() as u32;
    record.set("attempts", json!(attempts));
    for event in launch.events.unwrap_or_default() {
        let _ = record.push_event(Value::Object(event));
    }
    let event = if previous["id"] == leg["id"] {
        "review_transport_retry"
    } else {
        "review_quota_fallthrough"
    };
    let _ = record.push_event(json!({"event":event,"from":previous["id"],"to":leg["id"]}));
    record.set("exit_code", Value::Null);
    if record.save().is_err() {
        // The retry never acquired the run. Keep the prior receipt and diff binding for the pair.
        for key in record.to_value().as_object().unwrap().keys() {
            record.set(key, value[key].clone());
        }
        if archived {
            let _ = std::fs::rename(&archive, &log);
        }
        return Err(crate::errors::ToolError::Internal(
            "could not save review fallthrough".into(),
        ));
    }
    // The record names the slot now; a failed save above frees it instead (the guard drops).
    if let Some(slot) = slot {
        slot.keep();
    }
    let finish = hook_with_group(
        args,
        leg,
        next_attempt,
        checkout,
        allow_shas.clone(),
        group,
        followup.take(),
        gateway,
    );
    let finish =
        crate::review_cargo::finishing(state_of(record), run_id, &launch.env, cargo_target, finish);
    Ok(RunSpec {
        run_id: run_id.into(),
        job_id,
        program: launch.argv[0].clone().into(),
        args: launch.argv[1..].iter().map(Into::into).collect(),
        cwd: launch.cwd,
        env: launch
            .env
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
        stdin: launch.stdin.map(String::into_bytes),
        base: Default::default(),
        events: vec![],
        finish: Some(finish),
        allow_shas,
    })
}

/// Reset terminal evidence atomically with the next attempt's record state.
fn clear_terminal_review(record: &mut RunRecord) {
    for key in [
        "reason",
        "error",
        "exit_code",
        "request_side_model",
        "witness_kind",
        "served_model_mismatch",
        "verdict",
        "findings",
        "test_gaming",
        "finish_reason",
        "completion",
        "review_binding_error",
        "review_status",
        crate::checked_run_result::REFERENCE,
        "checked_review_gap",
    ] {
        record.set(key, Value::Null);
    }
    for key in ["served_model", "served_family"] {
        record.set(key, json!("unwitnessed"));
    }
    record.set(
        "served_witness_reason",
        json!("no authenticated harness telemetry; skipped or unobserved leg"),
    );
    for key in ["stdout_tail", "stderr_tail"] {
        record.set(key, json!(""));
    }
}

mod witness;
pub(crate) use witness::witness;

#[cfg(test)]
#[path = "review_retry_tests.rs"]
mod tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "review_retry_cargo_tests.rs"]
mod cargo_tests;
