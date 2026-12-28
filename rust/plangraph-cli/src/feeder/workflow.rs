use super::*;
use std::{fmt, path::Path};

pub(super) use super::launch_text::spawn_card;
use super::launch_text::{launch_text, status_path, Place};
use super::writer_order::Writer;

#[derive(Debug)]
pub enum ClaimError {
    Refused(String),
    Unavailable(String),
}
impl fmt::Display for ClaimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(e) => write!(f, "claim refused: {e}"),
            Self::Unavailable(e) => write!(f, "claim unavailable: {e}"),
        }
    }
}
#[derive(Debug)]
pub enum SpawnError {
    Claim(ClaimError),
    Start(String),
}
impl fmt::Display for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Claim(e) => e.fmt(f),
            Self::Start(e) => e.fmt(f),
        }
    }
}
/// A batch that may not go on, as the tick's row without its item.
fn stopped(reason: String, error: bool) -> Value {
    json!({"decision":"refused","reason":reason,"refusals":[reason],"error":error})
}
/// A claim step that failed and left nothing to retry in this tick.
fn failed(reason: String) -> Value {
    json!({"decision":"refused","reason":reason,"error":true})
}
mod claims;
use claims::{claim_batch, release_held, with_failures};

/// Run a bounded tick, continuing past item claim refusals and reporting drive faults on the tick.
#[allow(clippy::too_many_arguments)]
pub fn tick(
    ready: &Value,
    runs: &[Run],
    facts: &HostFacts,
    policy: &Policy,
    rules: &str,
    repo: &str,
    reviews: &str,
    dry: bool,
    launch: &mut impl Launch,
) -> Value {
    tick_with_writer(
        ready, runs, facts, policy, rules, repo, reviews, dry, launch, None,
    )
}

/// Execute a tick using the same model and leg for its decisions and its launches.
#[allow(clippy::too_many_arguments)]
pub(super) fn tick_with_writer(
    ready: &Value,
    runs: &[Run],
    facts: &HostFacts,
    policy: &Policy,
    rules: &str,
    repo: &str,
    reviews: &str,
    dry: bool,
    launch: &mut impl Launch,
    writer: Option<&Writer>,
) -> Value {
    let native = Writer::native();
    let writer = writer.unwrap_or(&native);
    let (mut ready, mut skipped) = match prepare_ready(ready) {
        Ok(v) => v,
        Err(e) => return json!({"decision":"refused","reason":e,"error":true,"refusals":[]}),
    };
    // A named proposal already checked its fixture requirement in the pinned card.
    if !policy.pick_input {
        super::specs::filter_postgres(
            ready["items"].as_array_mut().expect("validated items"),
            &mut skipped,
            Path::new(repo),
            &facts.host,
        );
    }
    let mut sim_runs = runs.to_vec();
    let mut sim_facts = facts.clone();
    if dry {
        sim_facts.kill_switch = false;
    }
    let mut rows = Vec::new();
    let mut parked = Vec::new();
    // A drive that cannot be read fails the tick, whatever it had listed before.
    let mut drive_fault = None;
    let stop = loop {
        let mut reasons = refusals(&sim_facts, policy, None);
        let batch = pick_batch(&ready, &sim_runs, policy);
        let Some(seed) = batch.first() else {
            break json!({"decision":"idle","reason":"no_eligible_item","refusals":reasons});
        };
        // The drives are asked before every start, with the writers this tick already started,
        // and only while the tick may still start one.
        if reasons.is_empty() {
            if !launch.time_left() {
                break json!({"decision":"idle","reason":"tick_budget"});
            }
            match launch.may_start(&sim_runs, policy) {
                Ok(()) => {}
                Err(NoStart::Full(reason)) => reasons.push(reason),
                Err(NoStart::Fault(reason)) => {
                    drive_fault = Some(reason.clone());
                    reasons.push(reason);
                }
            }
        }
        if let Some(reason) = reasons.first() {
            let mut row = json!({"decision":"refused","item_key":seed.key,"reason":reason,"refusals":reasons});
            if dry {
                row["first_refused"] = dry_decision::refused(&batch, &facts.host, reason);
            }
            break row;
        }
        if !launch.time_left() {
            break json!({"decision":"idle","reason":"tick_budget"});
        }
        // A dry tick proposes no more batches than a real one may still start this hour.
        let hold = if policy.one_start && !rows.is_empty() {
            Some(("one_start_per_tick".into(), false))
        } else if dry {
            policy.dry_starts.and_then(|(used, limit)| {
                super::live::hourly_hold((used.saturating_add(rows.len()), limit))
            })
        } else {
            launch.start_hold()
        };
        if let Some((reason, fault)) = hold {
            let mut row = json!({"decision":"refused","item_key":seed.key,"reason":reason,"refusals":[reason],"error":fault});
            if dry {
                row["first_refused"] = dry_decision::refused(&batch, &facts.host, &reason);
            }
            break row;
        }
        let (items, mut row) = if dry {
            let status = status_path(&batch, 0, reviews);
            let (mut card, brief) = launch_text(
                &batch,
                &Place {
                    repo,
                    reviews,
                    status: &status,
                    host: &facts.host,
                },
                policy,
                rules,
                writer,
            );
            if policy.pick_input
                && facts.fleet.known
                && facts.fleet.error.is_none()
                && facts.fleet.host_ok_24h == 0
                && card["writer_cap"].as_u64().is_some_and(|cap| cap > 1)
            {
                card["writer_cap"] = json!(1);
            }
            let row = json!({"decision":"would_spawn","host":facts.host,"leg":writer.leg,
                "reason":"eligible","card":card,"brief":brief});
            if policy.trial_pick && super::picks::Input::eligible(&row).is_none() {
                skipped.extend(batch.iter().map(
                    |task| json!({"item_key":task.key,"reason":super::picks::INELIGIBLE_PROPOSAL}),
                ));
                ready["items"]
                    .as_array_mut()
                    .expect("validated items")
                    .retain(|item| !batch.iter().any(|task| item["key"] == task.key));
                continue;
            }
            (batch, row)
        } else {
            let mut dropped = Vec::new();
            let claimed = claim_batch(&batch, launch, &mut dropped);
            ready["items"]
                .as_array_mut()
                .expect("validated items")
                .retain(|item| !dropped.iter().any(|drop| item["key"] == drop["item_key"]));
            skipped.extend(dropped);
            let held = match claimed {
                Ok(held) => held,
                Err(mut row) => {
                    row["item_key"] = json!(seed.key);
                    break row;
                }
            };
            if held.is_empty() {
                continue;
            }
            let claims = held
                .iter()
                .map(|(item, epoch)| (item.key.clone(), *epoch))
                .collect();
            // Members with a missing prerequisite or no start left are dropped; the rest is reserved.
            let checked = launch
                .parked(&claims)
                .map_err(|e| format!("prerequisite check failed: {e}"))
                .and_then(|blocked| {
                    if !blocked.is_empty() {
                        return Ok((blocked, true));
                    }
                    launch
                        .reserve(&claims)
                        .map(|rows| (rows, false))
                        .map_err(|e| format!("start budget unavailable: {e}"))
                });
            match checked {
                Ok((blocked, _)) if blocked.is_empty() => (),
                Ok((blocked, prerequisite)) => {
                    let retained = release_held(&held, launch, &mut skipped);
                    ready["items"]
                        .as_array_mut()
                        .expect("validated items")
                        .retain(|item| {
                            !blocked.iter().any(|park| park["item_key"] == item["key"])
                                && !retained
                                    .iter()
                                    .any(|(key, _)| item["key"].as_str() == Some(key))
                        });
                    if prerequisite {
                        parked.extend(blocked);
                    } else {
                        skipped.extend(blocked);
                    }
                    continue;
                }
                Err(error) => {
                    let failures = release_held(&held, launch, &mut skipped);
                    let reason = with_failures(error, &failures);
                    break json!({"decision":"refused","item_key":seed.key,"reason":reason,"error":true});
                }
            }
            let items: Vec<Task> = held.iter().map(|(task, _)| task.clone()).collect();
            let status = match launch.allocate_status(&status_path(&items, held[0].1, reviews)) {
                Ok(status) => status,
                Err(e) => {
                    launch.abandon(&claims, &format!("status file unavailable: {e}"));
                    let failures = release_held(&held, launch, &mut skipped);
                    let reason = with_failures(format!("status file unavailable: {e}"), &failures);
                    break json!({"decision":"refused","item_key":items[0].key,"reason":reason,"error":true});
                }
            };
            if let Err((reason, fault)) = launch.record_start(&items, &status) {
                // A local fault after the reservation is a failed start; a hold gives it back.
                if fault {
                    launch.abandon(&claims, &reason);
                } else {
                    launch.stand_down(&claims, &reason);
                }
                let failures = release_held(&held, launch, &mut skipped);
                let error = fault || !failures.is_empty();
                let reason = with_failures(reason, &failures);
                break json!({"decision":"refused","item_key":items[0].key,"reason":reason,"refusals":[reason],"error":error});
            }
            let (card, brief) = launch_text(
                &items,
                &Place {
                    repo,
                    reviews,
                    status: &status,
                    host: &facts.host,
                },
                policy,
                rules,
                writer,
            );
            let answer = launch.start_with_ownership(&card, &brief, &claims);
            let written = answer.as_ref().map_err(|(error, _)| error.as_str());
            let unwritten = launch.record_result(&status, written);
            // A result that could not be written is named whatever the spawner answered.
            let noted = |mut row: Value| {
                if let Some(error) = &unwritten {
                    row["start_record_error"] = json!(error);
                }
                row
            };
            match answer {
                Ok(run) => (items, noted(decided(run))),
                Err((e, true)) => {
                    let reason = format!("spawn outcome uncertain; claims retained: {e}");
                    break noted(
                        json!({"decision":"refused","item_key":items[0].key,"reason":reason,"error":true}),
                    );
                }
                Err((e, false)) => {
                    let failures = release_held(&held, launch, &mut skipped);
                    // A hold that stopped the spawn is reported as that hold.
                    if let Some((reason, fault)) = launch.revoked() {
                        let error = fault || !failures.is_empty();
                        let mut row = stopped(with_failures(reason, &failures), error);
                        row["item_key"] = json!(items[0].key);
                        break noted(row);
                    }
                    let reason = if failures.is_empty() {
                        format!("spawn failed; claim released: {e}")
                    } else {
                        failures.iter().fold(
                            format!("spawn failed: {e}"),
                            |reason, (key, error)| {
                                format!("{reason}; release failed: {error} ({key})")
                            },
                        )
                    };
                    break noted(
                        json!({"decision":"refused","item_key":items[0].key,"reason":reason,"error":true}),
                    );
                }
            }
        };
        row["category"] = json!(items.first().and_then(|item| item.fields.get("category")));
        let keys: Vec<String> = items.iter().map(|item| item.key.clone()).collect();
        row["refusals"] = json!([]);
        row["item_key"] = json!(keys[0]);
        if dry || keys.len() > 1 {
            row["item_keys"] = json!(keys);
        }
        // A start counts on the drives of its receipt; without them, on every drive, as every
        // simulated start does.
        let [cwd, cargo_build] = ["cwd", "cargo_build"].map(|field| row["run"][field].clone());
        rows.push(row);
        // Every accepted or simulated run consumes the same RAM and holds its scope until
        // the next tick resamples the host. A queued launch still owns its claims.
        sim_facts.running_writers += 1;
        sim_facts.fleet.tokens_last_hour = sim_facts
            .fleet
            .tokens_last_hour
            .saturating_add(policy.estimate_tokens);
        sim_facts.free_ram_bytes = sim_facts
            .free_ram_bytes
            .saturating_sub(policy.ram_per_run_bytes);
        sim_runs.push(Run {
            item_key: keys[0].clone(),
            item_keys: keys,
            files: items.into_iter().flat_map(|item| item.files).collect(),
            status: "running".into(),
            role: "implement".into(),
            host: facts.host.clone(),
            cwd,
            cargo_build,
            ..Run::default()
        });
    };
    let reasons = stop.get("refusals").cloned().unwrap_or_else(|| json!([]));
    let mut result = if let Some(first) = rows.first() {
        let mut result = first.clone();
        result["slots"] = json!(rows.len());
        result["stopped"] = stop["reason"].clone();
        if let Some(error) = stop.get("start_record_error") {
            result["start_record_error"] = error.clone();
        }
        result[if dry { "would_start" } else { "started" }] = json!(rows);
        if let Some(candidate) = stop.get("first_refused") {
            result["first_refused"] = candidate.clone();
        }
        if stop["error"] == true {
            // What was started stays reported; the tick as a whole failed.
            result["reason"] = stop["reason"].clone();
            result["error"] = json!(true);
            skipped.push(json!({"item_key":stop["item_key"],"reason":stop["reason"]}));
        }
        result
    } else {
        stop
    };
    result["refusals"] = reasons;
    result["skipped"] = json!(skipped);
    if let Some(reason) = drive_fault {
        result["reason"] = json!(reason);
        result["error"] = json!(true);
    }
    if !parked.is_empty() {
        result["parked"] = json!(parked);
    }
    result
}
