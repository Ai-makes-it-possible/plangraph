//! Admit, persist and reconcile the attempts of each planned review part.
use crate::{
    errors::ToolError,
    launch::PreparedLaunch,
    placement::{parameter, Args},
    review_part_scope::{PartDispatch, ScopePlan},
    review_split::{admit_group, aggregate_group_seats, save_seat_group, SeatVerdict},
    runs::Runs,
    seat_admission::{is_queue_refusal, Fixed, TOKEN_FIELD},
};
use pg_worker_core::{
    lockfile::try_lock,
    review_split::digest,
    run::record::{new_job_id, new_run_id},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const HEDGE_SECONDS: u64 = 25 * 60;
/// Stop dispatch after repeated hard launch failures to avoid flooding the host.
const LAUNCH_FAILURE_LIMIT: usize = 3;
#[path = "review_part_attempt.rs"]
mod attempt;
use attempt::{inspect, needs_attempt};
#[path = "review_part_state.rs"]
mod state_file;
use state_file::Saved;
#[path = "review_part_launch.rs"]
mod launch;
use launch::start;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Attempt {
    id: String,
    dispatched: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    parameter_refused: bool,
}

/// Consecutive launch failures after one more launch: a start resets the count (`None`), a parameter
/// refusal keeps it (it fails only its own part), any other launch error adds one.
fn next_launch_failures(count: usize, failure_was_refusal: Option<bool>) -> usize {
    match failure_was_refusal {
        None => 0,
        Some(true) => count,
        Some(false) => count + 1,
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Execute one family slot of a manifest under the spawner's normal admission policy.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run<L: Into<PreparedLaunch>>(
    runs: &Runs,
    state: &Path,
    args: &Args,
    host: &str,
    role: &Value,
    route: &Value,
    leg: &Value,
    cwd: &Path,
    dry: bool,
    scopes: &ScopePlan,
    launch: &mut impl FnMut(&Path, &mut Value) -> Result<L, ToolError>,
) -> Result<Value, ToolError> {
    let manifest = &scopes.plan.manifest;
    let manifest_digest = manifest.digest();
    let native = args["card"]["native_writer_run"].is_string();
    // Retry the same native slot when quota changes which route leg serves it.
    let leg_id = leg["id"].as_str().unwrap_or_default();
    let slot = if native {
        pg_worker_core::review_split::required_review_leg(leg_id).map_or(leg_id, |seat| seat.id)
    } else {
        leg_id
    };
    let key = digest(
        &serde_json::to_vec(&json!([
            "pinned-part-v2",
            manifest_digest,
            slot,
            args["card"],
            args["prompt"],
            args.get("review_of"),
            dry
        ]))
        .expect("review dispatch identity serializes"),
    );
    let group = format!("seats-{}", &key[..32]);
    let directory = state.join("review-parts");
    let path = directory.join(format!("{key}.json"));
    let total = manifest.parts.len();
    let target_count = total - scopes.covered.len();
    if target_count == 0
        && !path
            .try_exists()
            .map_err(|_| parameter("review part state is unavailable"))?
    {
        return Ok(Value::Null);
    }
    std::fs::create_dir_all(&directory)
        .map_err(|_| parameter("review part state directory unavailable"))?;
    let _lock = try_lock(&directory.join(format!("{key}.lock")))
        .map_err(|_| parameter("review part lock unavailable"))?
        .ok_or_else(|| parameter("this review part group is already dispatching"))?;
    let reused: Vec<_> = scopes
        .reused
        .iter()
        .filter(|proof| proof["record"]["chosen_leg"]["id"] == leg["id"])
        .filter(|proof| {
            proof["index"]
                .as_u64()
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| index.checked_sub(1))
                .is_some_and(|index| !scopes.covered.contains(&index))
        })
        .collect();
    let reused_at = |index| {
        reused
            .iter()
            .find(|proof| proof["index"] == json!(index + 1usize))
            .map(|proof| &proof["record"])
    };
    let configured_attempts = scopes.limits.max_attempts_per_part;
    let attempt_limit = if native {
        configured_attempts.min(crate::native_writer::NO_VERDICT_ATTEMPTS)
    } else {
        configured_attempts
    };
    let mut saved = Saved::load(&path, total)?;
    let deadline = Instant::now() + crate::runs::wait_duration(args.get("wait_seconds"));
    let policy = attempt::seat_policy(route, args["card"]["review_parts"] == true);
    let mut inherited = args.contains_key(TOKEN_FIELD);
    let mut first_pass = true;
    let mut launch_failures = 0;
    let mut records = Vec::new();
    let mut full_legs = BTreeSet::new();
    let mut unavailable = BTreeSet::new();
    let mut spare_refusals = BTreeMap::new();
    loop {
        full_legs.clear();
        let mut complete = true;
        for index in 0..total {
            if scopes.covered.contains(&index) {
                continue;
            }
            if let Some(record) = reused_at(index) {
                if dry {
                    records.push(record.clone());
                }
                continue;
            }
            let attempts = &mut saved.attempts[index];
            let (accepted, active, latest) = inspect(state, attempts);
            if let Some((verdict, record)) = accepted {
                spare_refusals.remove(&index);
                complete &= active.is_none() || verdict != SeatVerdict::Pass;
                if dry {
                    records.push(record);
                }
                continue;
            }
            if let Some(attempt) = attempts.last().filter(|_| dry) {
                if let Ok(record) = crate::records::read_record(state, &json!(attempt.id)) {
                    records.push(record);
                    continue;
                }
                attempts.clear();
            }
            if attempts
                .last()
                .is_some_and(|attempt| attempt.parameter_refused)
            {
                complete &= active.is_none();
                continue;
            }
            let allow_fallthrough = args.get("no_fallthrough") != Some(&json!(true));
            let next_leg = attempt::next_leg(
                state,
                route,
                leg,
                latest.as_ref(),
                scopes,
                index,
                allow_fallthrough,
            )
            .or_else(|| native.then_some(leg))
            .filter(|leg| {
                leg["id"]
                    .as_str()
                    .is_none_or(|id| !unavailable.contains(id))
            });
            let attempt_limit = if latest
                .as_ref()
                .is_some_and(|record| record["reason"] == "no_verdict")
            {
                attempt_limit.min(crate::native_writer::NO_VERDICT_ATTEMPTS)
            } else {
                attempt_limit
            };
            let exhausted = attempts.len() >= attempt_limit || next_leg.is_none();
            complete &= exhausted && active.is_none();
            let Some(next_leg) = next_leg else {
                continue;
            };
            if (native && active.is_some())
                || !needs_attempt(attempts.len(), attempt_limit, active, unix_seconds())
            {
                continue;
            }
            if !first_pass && Instant::now() >= deadline {
                continue;
            }
            let leg_id = next_leg["id"].as_str().unwrap_or_default();
            let existing = inherited && next_leg["id"] == leg["id"];
            if full_legs.contains(leg_id) {
                continue;
            }
            let mut alternate;
            let route = if next_leg["id"] == leg["id"] {
                route
            } else {
                alternate = route.clone();
                alternate["first_leg"] = next_leg.clone();
                alternate["legs"] = json!([next_leg]);
                &alternate
            };
            let mut admission = route.clone();
            admission["seat_admission"] = policy.clone();
            let mut slot = Vec::new();
            let child = match admit_group(
                state,
                &admission,
                if existing { 1 } else { 2 },
                dry,
                args,
                &mut slot,
                &mut Fixed(admission.clone()),
            ) {
                Ok(child) => child,
                Err(error) if is_queue_refusal(&error) => {
                    if args["card"]["review_parts"] == true
                        && crate::seat_admission::is_rate_limited(&error)
                    {
                        unavailable.insert(leg_id.to_owned());
                    }
                    if scopes.spare {
                        let message = error.into_error_data().message;
                        let skip = crate::spawn::route_skip(&next_leg["id"], &message, Value::Null);
                        spare_refusals.insert(index, skip);
                    }
                    full_legs.insert(leg_id);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let (id, job) = (new_run_id(), new_job_id());
            saved.attempts[index].push(Attempt {
                id: id.clone(),
                dispatched: unix_seconds(),
                failure: None,
                parameter_refused: false,
            });
            if !dry {
                saved.save(&path)?;
            }
            let part = PartDispatch {
                group: &group,
                manifest,
                digest: &manifest_digest,
                index,
                bytes: &scopes.plan.patches[index],
                inline: scopes.inline,
            };
            let result = start(
                runs, state, child, host, role, route, next_leg, cwd, dry, &id, &job, &part, launch,
            );
            if existing
                && (result.is_ok() || crate::records::read_record(state, &json!(id)).is_ok())
            {
                inherited = false;
            }
            if dry {
                result?;
                records.push(crate::records::read_record(state, &json!(id))?);
                saved.save(&path)?;
            } else if let Err(error) = result {
                let data = error.clone().into_error_data();
                let refused = saved.launch_failed(&path, index, &data)?;
                let unavailable_here = crate::seat_fallback::is_unavailable(&error);
                if scopes.spare {
                    if !unavailable_here {
                        return Err(error);
                    }
                    spare_refusals.insert(
                        index,
                        crate::spawn::route_skip(&next_leg["id"], &data.message, Value::Null),
                    );
                }
                if args["card"]["review_parts"] == true && unavailable_here {
                    unavailable.insert(leg_id.to_owned());
                }
                launch_failures = next_launch_failures(launch_failures, Some(refused));
                if launch_failures >= LAUNCH_FAILURE_LIMIT {
                    break;
                }
            } else {
                spare_refusals.remove(&index);
                launch_failures = next_launch_failures(launch_failures, None);
            }
        }
        if dry || complete || launch_failures >= LAUNCH_FAILURE_LIMIT || Instant::now() >= deadline
        {
            break;
        }
        first_pass = false;
        std::thread::sleep(Duration::from_millis(100));
        if Instant::now() >= deadline {
            break;
        }
    }
    let mut usable = records.len();
    let mut exhausted_parts = Vec::new();
    let mut started = 0;
    if !dry {
        usable = 0;
        records = saved
            .attempts
            .iter()
            .enumerate()
            .filter_map(|(index, attempts)| {
                let targeted = !scopes.covered.contains(&index);
                if let Some(record) = reused_at(index) {
                    usable += 1;
                    started += 1;
                    return Some(record.clone());
                }
                let (verdict, active, latest) = inspect(state, attempts);
                let record = match verdict {
                    Some((SeatVerdict::Pass, _)) if active.is_some() => {
                        latest.filter(|record| !crate::runs::terminal(record))
                    }
                    Some((_, record)) => {
                        usable += usize::from(targeted);
                        Some(record)
                    }
                    None => {
                        if native
                            && active.is_none()
                            && attempts.len() >= attempt_limit
                            && latest.is_some()
                            && !attempts.iter().any(|attempt| attempt.parameter_refused)
                        {
                            exhausted_parts.push(index + 1);
                        }
                        latest
                    }
                };
                started += usize::from(targeted && record.is_some());
                record
            })
            .collect();
    }
    let mut envelope = aggregate_group_seats(state, &group, &records, dry);
    envelope["manifest"] = json!(manifest);
    envelope["manifest_digest"] = json!(manifest_digest);
    envelope["part_attempts"] = json!(saved.attempts);
    envelope["exhausted_parts"] = json!(exhausted_parts);
    if !spare_refusals.is_empty() {
        envelope["spare_refusals"] = Value::Array(spare_refusals.into_values().collect());
    }
    envelope["reused"] = Value::Array(
        reused
            .into_iter()
            .map(|proof| json!({"run_id":proof["run_id"],"index":proof["index"]}))
            .collect(),
    );
    // Only a consumer that joins every independently served family may accept this head.
    if !dry {
        envelope["passed"] = json!(false);
        if usable != target_count || envelope["verdict"] == "PASS" {
            if envelope["verdict"] != "REQUEST_CHANGES" && envelope["verdict"] != "NOREVIEW" {
                envelope["verdict"] = json!("FAIL");
            }
            if usable != target_count {
                envelope["incomplete"] = json!(true);
                envelope["unstarted_groups"] = json!(target_count - started);
                if started < target_count {
                    envelope["status"] = json!("failed");
                }
            }
            let reason = saved
                .attempts
                .iter()
                .enumerate()
                .rev()
                .filter(|(index, _)| !scopes.covered.contains(index))
                .filter_map(|(_, attempts)| attempts.last())
                .find_map(|attempt| attempt.failure.as_deref())
                .unwrap_or(if !full_legs.is_empty() {
                    "review_parts_waiting_for_slots"
                } else if usable == target_count {
                    "review_parts_need_family_join"
                } else {
                    "review_parts_incomplete"
                });
            envelope["reason"] = json!(reason);
        }
    }
    save_seat_group(state, &envelope)?;
    Ok(envelope)
}

#[cfg(test)]
#[path = "review_part_executor_unit_tests.rs"]
mod tests;
