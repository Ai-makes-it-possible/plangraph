//! Admit, persist and reconcile the attempts of each planned review part.
use crate::{
    errors::ToolError,
    launch::PreparedLaunch,
    placement::{parameter, Args},
    review_part_scope::{PartDispatch, ScopePlan},
    review_split::{admit_group, save_seat_group, SeatVerdict},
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
use attempt::{inspect, inspect_read, needs_attempt};
#[path = "review_part_state.rs"]
mod state_file;
use state_file::Saved;
#[path = "review_part_launch.rs"]
mod launch;
use launch::start;
#[path = "review_part_envelope.rs"]
mod envelope;
#[path = "review_part_stop.rs"]
pub(crate) mod stop;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Attempt {
    id: String,
    dispatched: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    parameter_refused: bool,
    /// The seat finished and its answer was read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    settled: bool,
    /// The leg's model is gone. Such an attempt does not use the part's attempt budget.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    gone: bool,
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
    let key = digest(
        &serde_json::to_vec(&json!([
            "pinned-part-v2",
            manifest_digest,
            leg["id"],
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
    let mut saved = Saved::load(&path, total)?;
    let writer = args
        .get("card")
        .and_then(|card| card["native_writer_run"].as_str());
    let owner = writer.unwrap_or(&group);
    let stopped = stop::Stopped::of(state, args, &manifest_digest);
    // Seats that found no leg, for the reason that ends the review.
    let mut stuck = Vec::new();
    let deadline = Instant::now() + crate::runs::wait_duration(args.get("wait_seconds"));
    let policy = attempt::seat_policy(route, args["card"]["review_parts"] == true);
    let mut inherited = args.contains_key(TOKEN_FIELD);
    let mut first_pass = true;
    let mut launch_failures = 0;
    let mut records = Vec::new();
    let mut full_legs = BTreeSet::new();
    let mut unavailable = BTreeSet::new();
    let mut spare_refusals = BTreeMap::new();
    'review: loop {
        if !dry {
            if stop::settle(state, owner, &mut saved, &stopped)? {
                saved.save(&path)?;
            }
            if stopped.reason().is_some() {
                break;
            }
        }
        full_legs.clear();
        stuck.clear();
        let mut complete = true;
        for index in 0..total {
            if !dry && stopped.reason().is_some() {
                break 'review;
            }
            if scopes.covered.contains(&index) {
                continue;
            }
            if let Some(record) = envelope::reused_at(&reused, index) {
                if dry {
                    records.push(record.clone());
                }
                continue;
            }
            let attempts = &mut saved.attempts[index];
            let (accepted, active, latest) = if dry {
                inspect(state, attempts)
            } else {
                inspect_read(state, attempts)
            };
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
            let refused_legs = stop::Refused::load(state, owner).legs();
            let spent = attempts.iter().filter(|attempt| !attempt.gone).count();
            let next_leg = attempt::next_leg(
                state,
                route,
                leg,
                latest.as_ref(),
                scopes,
                index,
                attempt::Fallthrough {
                    allowed: args.get("no_fallthrough") != Some(&json!(true)),
                    refused: &refused_legs,
                },
            )
            .filter(|leg| {
                leg["id"]
                    .as_str()
                    .is_none_or(|id| !unavailable.contains(id))
            });
            let exhausted = spent >= scopes.limits.max_attempts_per_part || next_leg.is_none();
            complete &= exhausted && active.is_none();
            let Some(next_leg) = next_leg else {
                if !refused_legs.is_empty() && active.is_none() {
                    stuck.push(index);
                }
                continue;
            };
            if !needs_attempt(
                spent,
                scopes.limits.max_attempts_per_part,
                active,
                unix_seconds(),
            ) {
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
            // The slot may be free because a seat just ended with an answer that changes this,
            // and another review of this writer run may have refused the leg meanwhile.
            if !dry {
                if stop::settle(state, owner, &mut saved, &stopped)? {
                    saved.save(&path)?;
                }
                if stopped.reason().is_some() {
                    break 'review;
                }
                if stop::Refused::load(state, owner).legs().contains(leg_id) {
                    complete = false;
                    continue;
                }
            }
            let (id, job) = (new_run_id(), new_job_id());
            saved.attempts[index].push(Attempt {
                id: id.clone(),
                dispatched: unix_seconds(),
                failure: None,
                parameter_refused: false,
                settled: false,
                gone: false,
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
    if !dry && stop::settle(state, owner, &mut saved, &stopped)? {
        saved.save(&path)?;
    }
    let refused = stop::Refused::load(state, owner);
    let stuck: Vec<&str> = stuck
        .iter()
        .flat_map(|&index| &saved.attempts[index])
        .map(|attempt| attempt.id.as_str())
        .collect();
    let no_answer_left = (!stuck.is_empty())
        .then(|| refused.explaining(&stuck, route))
        .flatten();
    let envelope = envelope::Group {
        state,
        id: &group,
        scopes,
        manifest_digest: &manifest_digest,
        saved: &saved,
        reused,
        dry,
        waiting_for_slots: !full_legs.is_empty(),
        stopped: (!dry).then(|| stopped.reason()).flatten(),
        ended: no_answer_left.map(stop::Answer::describe),
    }
    .join(records, spare_refusals.into_values().collect(), &refused);
    save_seat_group(state, &envelope)?;
    Ok(envelope)
}

#[cfg(test)]
#[path = "review_part_executor_unit_tests.rs"]
mod tests;
