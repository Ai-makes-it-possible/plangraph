//! Admit, persist and reconcile the attempts of each planned review part.
use crate::{
    errors::ToolError,
    launch::LaunchSpec,
    placement::{parameter, Args},
    review_part_scope::{PartDispatch, ScopePlan},
    review_split::{admit_group, aggregate_group_seats, save_seat_group, SeatVerdict},
    runs::Runs,
};
use pg_worker_core::{
    lockfile::try_lock,
    review_split::digest,
    run::{
        record::{new_job_id, new_run_id},
        record_io::atomic_write_private,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const HEDGE_SECONDS: u64 = 25 * 60;
/// Consecutive launch failures after which a group stops dispatching: a broken launch path fails every
/// part the same way, and retrying each part of a large manifest floods the host with launch processes.
const LAUNCH_FAILURE_LIMIT: usize = 3;
#[path = "review_part_attempt.rs"]
mod attempt;
use attempt::{inspect, needs_attempt};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Attempt {
    id: String,
    dispatched: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    parameter_refused: bool,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    attempts: Vec<Vec<Attempt>>,
}

impl Saved {
    fn load(path: &Path, total: usize) -> Result<Self, ToolError> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let saved: Self = serde_json::from_slice(&bytes)
                    .map_err(|_| parameter("review part state is unreadable"))?;
                if saved.attempts.len() != total
                    || !saved
                        .attempts
                        .iter()
                        .flatten()
                        .all(|attempt| pg_worker_core::run::record::valid_run_id(&attempt.id))
                {
                    return Err(parameter("review part state differs from manifest"));
                }
                Ok(saved)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                attempts: vec![vec![]; total],
            }),
            Err(_) => Err(parameter("review part state is unavailable")),
        }
    }

    fn save(&self, path: &Path) -> Result<(), ToolError> {
        atomic_write_private(
            path,
            &serde_json::to_vec(self).expect("review attempt state serializes"),
        )
        .map_err(|_| parameter("could not save review part attempts"))
    }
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
pub(crate) fn run(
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
    launch: &mut impl FnMut(&Path, &Value) -> Result<LaunchSpec, ToolError>,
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
    std::fs::create_dir_all(&directory)
        .map_err(|_| parameter("review part state directory unavailable"))?;
    let _lock = try_lock(&directory.join(format!("{key}.lock")))
        .map_err(|_| parameter("review part lock unavailable"))?
        .ok_or_else(|| parameter("this review part group is already dispatching"))?;
    let path = directory.join(format!("{key}.json"));
    let reused: Vec<_> = scopes
        .reused
        .iter()
        .filter(|proof| proof["record"]["served_family"] == leg["family"])
        .collect();
    let reused_at = |index| {
        reused
            .iter()
            .find(|proof| proof["index"] == json!(index + 1usize))
            .map(|proof| &proof["record"])
    };
    let total = manifest.parts.len();
    let mut saved = Saved::load(&path, total)?;
    let deadline = Instant::now() + crate::runs::wait_duration(args.get("wait_seconds"));
    let mut held = Vec::new();
    let mut admitted = 0;
    let mut first_pass = true;
    let mut launch_failures = 0;
    let mut records;
    loop {
        records = Vec::with_capacity(total);
        let mut complete = true;
        for index in 0..total {
            if let Some(record) = reused_at(index) {
                records.push(record.clone());
                continue;
            }
            let attempts = &mut saved.attempts[index];
            let (accepted, active, latest) = inspect(state, attempts);
            if let Some((verdict, record)) = accepted {
                complete &= active.is_none() || verdict == SeatVerdict::RequestChanges;
                records.push(record);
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
            let next_leg = attempt::next_leg(
                state,
                route,
                leg,
                latest.as_ref(),
                scopes,
                index,
                args.get("no_fallthrough") != Some(&json!(true)),
            );
            let limit = if latest
                .as_ref()
                .is_some_and(|record| record["reason"] == "no_verdict")
            {
                scopes.limits.max_attempts_per_part.min(2)
            } else {
                scopes.limits.max_attempts_per_part
            };
            let exhausted = attempts.len() >= limit || next_leg.is_none();
            complete &= exhausted && active.is_none();
            let Some(next_leg) = next_leg else {
                continue;
            };
            if !needs_attempt(attempts.len(), limit, active, unix_seconds()) {
                continue;
            }
            if !first_pass && Instant::now() >= deadline {
                continue;
            }
            let (id, job) = (new_run_id(), new_job_id());
            let mut alternate;
            let route = if next_leg["id"] == leg["id"] {
                route
            } else {
                alternate = route.clone();
                alternate["first_leg"] = next_leg.clone();
                alternate["legs"] = json!([next_leg]);
                &alternate
            };
            let existing = admitted == 0 && args.contains_key(crate::seat_admission::TOKEN_FIELD);
            let reservation_index = if existing { 1 } else { 2 };
            let previously_held = held.len();
            let child = admit_group(
                state,
                route,
                reservation_index,
                dry,
                args,
                &mut held,
                &mut crate::seat_admission::Fixed(route.clone()),
            )?;
            admitted += 1;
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
            if dry {
                result?;
                records.push(crate::records::read_record(state, &json!(id))?);
                saved.save(&path)?;
            } else if let Err(error) = result {
                held.truncate(previously_held);
                let error = error.into_error_data();
                let message = error.message.into_owned();
                eprintln!("review part {} attempt {id}: {message}", index + 1);
                let attempt = saved.attempts[index].last_mut().expect("attempt was saved");
                attempt.failure = Some(message);
                let refused = error.code == rmcp::model::ErrorCode::INVALID_PARAMS;
                attempt.parameter_refused = refused;
                saved.save(&path)?;
                launch_failures = next_launch_failures(launch_failures, Some(refused));
                if launch_failures >= LAUNCH_FAILURE_LIMIT {
                    break;
                }
            } else {
                launch_failures = next_launch_failures(launch_failures, None);
            }
        }
        if dry || complete || launch_failures >= LAUNCH_FAILURE_LIMIT || Instant::now() >= deadline
        {
            break;
        }
        first_pass = false;
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut usable = records.len();
    if !dry {
        usable = 0;
        records = saved
            .attempts
            .iter()
            .enumerate()
            .filter_map(|(index, attempts)| {
                if let Some(record) = reused_at(index) {
                    usable += 1;
                    return Some(record.clone());
                }
                let (verdict, active, latest) = inspect(state, attempts);
                match verdict {
                    Some((SeatVerdict::Pass, _)) if active.is_some() => {
                        latest.filter(|record| !crate::runs::terminal(record))
                    }
                    Some((_, record)) => {
                        usable += 1;
                        Some(record)
                    }
                    None => latest,
                }
            })
            .collect();
    }
    let mut envelope = aggregate_group_seats(state, &group, &records, dry);
    envelope["manifest"] = json!(manifest);
    envelope["manifest_digest"] = json!(manifest_digest);
    envelope["part_attempts"] = json!(saved.attempts);
    envelope["reused"] = json!(reused);
    // Only a consumer that joins every independently served family may accept this head.
    if !dry {
        envelope["passed"] = json!(false);
        if usable != total || envelope["verdict"] == "PASS" {
            if envelope["verdict"] != "REQUEST_CHANGES" && envelope["verdict"] != "NOREVIEW" {
                envelope["verdict"] = json!("FAIL");
            }
            if usable != total {
                envelope["incomplete"] = json!(true);
                envelope["unstarted_groups"] = json!(total - records.len());
                if records.len() < total {
                    envelope["status"] = json!("failed");
                }
            }
            let reason = saved
                .attempts
                .iter()
                .flatten()
                .rev()
                .find_map(|attempt| attempt.failure.as_deref())
                .unwrap_or(if usable == total {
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

/// Pin the child card to its manifest before preparing and starting the assigned seat.
#[allow(clippy::too_many_arguments)]
fn start(
    runs: &Runs,
    state: &Path,
    mut child: Args,
    host: &str,
    role: &Value,
    route: &Value,
    leg: &Value,
    cwd: &Path,
    dry: bool,
    id: &str,
    job: &str,
    part: &PartDispatch<'_>,
    launch: &mut impl FnMut(&Path, &Value) -> Result<LaunchSpec, ToolError>,
) -> Result<Value, ToolError> {
    child.insert("no_fallthrough".into(), json!(true));
    let reference = &mut child["card"]["diff_ref"];
    let paths = &part.manifest.parts[part.index].paths;
    if paths.is_empty() {
        if let Some(reference) = reference.as_object_mut() {
            reference.remove("paths");
        }
    } else {
        reference["paths"] = json!(paths);
    }
    if reference["repo_id"].is_string() {
        reference["base_sha"] = json!(part.manifest.base);
        reference["head_sha"] = json!(part.manifest.head);
    } else {
        reference["base"] = json!(part.manifest.base);
        reference["head"] = json!(part.manifest.head);
    }
    let mut spec = launch(
        state,
        &json!({
            "run_id":id, "job_id":job, "role":role, "dry_run":dry, "leg":leg,
            "writer_families":child.get("writer_families").cloned().unwrap_or(json!([])),
            "review_of":child.get("review_of"), "prompt":child["prompt"],
            "card":child["card"], "cwd":cwd, "state":state, "defer_inline_diff":true
        }),
    )?;
    let dispatch = crate::prompt::prepare_part_launch(&child, leg, &mut spec, dry)?;
    runs.start_prepared(
        state,
        &child,
        host,
        role,
        route,
        leg,
        id,
        job,
        spec,
        dispatch.as_ref(),
        &json!({}),
        dry,
        Some(part),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_failure_count_resets_on_start_and_skips_refusals() {
        let mut count = 0;
        for outcome in [
            Some(false),
            Some(false),
            None,
            Some(false),
            Some(true),
            Some(false),
        ] {
            count = next_launch_failures(count, outcome);
        }
        assert_eq!(count, 2);
        assert_eq!(
            next_launch_failures(count, Some(false)),
            LAUNCH_FAILURE_LIMIT
        );
    }

    #[test]
    fn fix_bhxe_hedged_part_keeps_the_stricter_completed_verdict() {
        let state = tempfile::tempdir().unwrap();
        let attempts = [("run-pass", "PASS"), ("run-changes", "REQUEST_CHANGES")]
            .into_iter()
            .enumerate()
            .map(|(index, (id, verdict))| {
                let path = state.path().join("runs").join(id).join("record.json");
                pg_worker_core::run::record_io::atomic_write_private(
                    &path,
                    &serde_json::to_vec(&json!({"run_id":id,"status":"completed","exit_code":0,
                        "ended":index+1,"verdict":verdict,"stdout_tail":format!("VERDICT: {verdict}\n")}))
                    .unwrap(),
                )
                .unwrap();
                Attempt {
                    id: id.into(),
                    dispatched: index as u64,
                    failure: None,
                    parameter_refused: false,
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            inspect(state.path(), &attempts).0.unwrap().1["run_id"],
            "run-changes"
        );
    }

    #[test]
    fn missing_verdict_reseats_only_its_part() {
        let now = 10_000;
        assert!(needs_attempt(1, 3, None, now));
        assert!(!needs_attempt(1, 3, Some(now - HEDGE_SECONDS + 1), now));
        assert!(needs_attempt(1, 3, Some(now - HEDGE_SECONDS), now));
        assert!(!needs_attempt(3, 3, None, now));
        assert!(attempt::missing_scope(
            "Could not read the diff.\nVERDICT: REQUEST_CHANGES"
        ));
        assert!(!attempt::missing_scope(
            "HIGH src/lib.rs:1 - wrong caller\nVERDICT: REQUEST_CHANGES"
        ));
    }
}
