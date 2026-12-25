use super::*;
use std::{fmt, path::Path};

pub(super) use super::launch_text::spawn_card;
use super::launch_text::{batch_brief, batch_card, status_path};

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
/// Claim every member of `batch` in order, then keep the claims that hold their files against
/// every other claimed item. Only claims this host holds count as its own batch: a member
/// another host holds is a rival like any other item. A refused claim or a yielded reservation
/// excludes that item from future picks and releases this batch before recomputing it.
/// Infrastructure failures release every claim of this batch. The items dropped on the way,
/// with their reasons, go to `dropped` even when the batch fails.
fn claim_batch(
    batch: &[Task],
    launch: &mut impl Launch,
    dropped: &mut Vec<Value>,
) -> Result<Vec<(Task, u64)>, Value> {
    let mut claimed: Vec<(Task, u64)> = Vec::new();
    for item in batch {
        // The switch and the limits are read again before each claim.
        if let Some((reason, fault)) = launch.start_hold() {
            let failures = release_held(&claimed, launch, dropped);
            let error = fault || !failures.is_empty();
            return Err(stopped(with_failures(reason, &failures), error));
        }
        match launch.claim(&item.key) {
            Ok(epoch) => claimed.push((item.clone(), epoch)),
            Err(ClaimError::Refused(reason)) => {
                dropped.push(json!({"item_key":item.key,"reason":reason}));
                // The highest-priority item is out: the caller picks again from the rest.
                if claimed.is_empty() && item.key == batch[0].key {
                    return Ok(Vec::new());
                }
            }
            Err(e) => {
                let failures = release_held(&claimed, launch, dropped);
                return Err(failed(with_failures(e.to_string(), &failures)));
            }
        }
    }
    // Claims this host still holds or has not checked yet: a member that yielded is released
    // and no longer a batch mate for the checks after it.
    let mut own: Vec<String> = claimed.iter().map(|(t, _)| t.key.clone()).collect();
    let mut held: Vec<(Task, u64)> = Vec::new();
    for (at, (item, epoch)) in claimed.iter().enumerate() {
        match launch.rival(&item.key, &item.files, &own) {
            Ok(None) => held.push((item.clone(), *epoch)),
            Ok(Some(rival)) => {
                let reason = match launch.release_pending(&item.key, *epoch, own.len() as u32) {
                    Ok(()) => format!("files_reserved_by:{rival}"),
                    Err(e) => format!("files_reserved_by:{rival}; release failed: {e}; claim left to keeper lease"),
                };
                own.retain(|key| *key != item.key);
                dropped.push(json!({"item_key":item.key,"reason":reason}));
            }
            Err(e) => {
                // Release what is still claimed: the held members and this one with the
                // unchecked rest. A yielded member was released already.
                let mut pending = held.clone();
                pending.extend(claimed[at..].iter().cloned());
                let failures = release_held(&pending, launch, dropped);
                return Err(failed(with_failures(
                    format!("reservation check failed: {e}"),
                    &failures,
                )));
            }
        }
    }
    // A dropped member may have been the only link between two other members. Start a fresh
    // selection from the next ready inventory so every launched batch is connected.
    if held.len() != batch.len() {
        release_held(&held, launch, dropped);
        return Ok(Vec::new());
    }
    Ok(held)
}
/// Release each claim by its own epoch; the failures, as (key, error), stay held until expiry.
fn release_held(
    held: &[(Task, u64)],
    launch: &mut impl Launch,
    skipped: &mut Vec<Value>,
) -> Vec<(String, String)> {
    held.iter()
        .enumerate()
        .filter_map(|(at, (item, epoch))| {
            launch
                .release_pending(&item.key, *epoch, (held.len() - at) as u32)
                .err()
                .map(|e| {
                    skipped
                        .push(json!({"item_key":item.key,"reason":format!("release failed: {e}; claim left to keeper lease")}));
                    (item.key.clone(), e)
                })
        })
        .collect()
}
fn with_failures(reason: String, failures: &[(String, String)]) -> String {
    failures.iter().fold(reason, |reason, (key, error)| {
        format!("{reason}; release of {key} failed: {error}")
    })
}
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
    let (mut ready, mut skipped) = match prepare_ready(ready) {
        Ok(v) => v,
        Err(e) => return json!({"decision":"refused","reason":e,"error":true,"refusals":[]}),
    };
    super::specs::filter_postgres(
        ready["items"].as_array_mut().expect("validated items"),
        &mut skipped,
        Path::new(repo),
        &facts.host,
    );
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
            let card = batch_card(&batch, repo, reviews, &status, policy, &facts.host);
            let row = json!({"decision":"would_spawn","host":facts.host,"leg":WRITER_LEG,"reason":"eligible",
                "brief":batch_brief(&batch, rules, &status, &card),"card":card});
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
            let card = batch_card(&items, repo, reviews, &status, policy, &facts.host);
            let brief = batch_brief(&items, rules, &status, &card);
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
