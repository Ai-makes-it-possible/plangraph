//! Explicit authorization of a single trial pick.
use super::{decision_for_pick, Options};
use crate::feeder::{
    adapters::{Adapters, Env, Keeper, Transport},
    deadline::{check_source, work_deadline, Deadlines},
    picks::{self, PickAdmission, PickFailure, Saved},
    places, TICK_DEADLINE_SECS, TICK_LAUNCH_SECS,
};
use pg_worker_core::{host_launch::feeder_off, run::chain_record};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn run(home: &Path, env: &Env, o: &Options, state: &Path, id: &str) -> i32 {
    let row = match start(home, env, o, state, id) {
        Ok(answer) => json!({"decision":"started_pick", "run":answer}),
        Err(reason) => json!({"decision":"refused", "reason":reason, "pick_id":id, "error":true}),
    };
    println!("{row}");
    super::state::exit_code(&row)
}

fn start(home: &Path, env: &Env, o: &Options, state: &Path, id: &str) -> Result<Value, String> {
    if !pg_worker_core::run::record::valid_run_id(id) || !state.is_dir() {
        return Err("unknown_pick".into());
    }
    let _guard = picks::lock(state)?;
    let mut pick = Saved::read(state, id)?.ok_or("unknown_pick")?;
    let spawner = places::spawner_state(env, home);
    let keeper = Keeper { env };
    let adapter = Adapters {
        keeper,
        env,
        repo: o.repo.clone(),
        state: state.into(),
        host: String::new(),
        gate: None,
    };

    if let Some(answer) = pick.answer(state)? {
        if answer["owner_receipt_pending"] == true {
            if let Ok(Some(found)) = adapter.recover_pick(&pick) {
                if answer["run_id"] != found.run {
                    return Err("pick_admission_conflict".into());
                }
                if found.has_pick {
                    return settle(state, &spawner, &pick, found);
                }
            }
        }
        return Ok(answer);
    }
    if pick.receipt.common.state == "dispatching" {
        // An absent answer cannot make it safe to ask another computer to start.
        return match adapter.recover_pick(&pick)? {
            Some(found) => settle(state, &spawner, &pick, found),
            None => Err("pick_launch_outcome_unknown".into()),
        };
    }
    if matches!(pick.receipt.common.state.as_str(), "expired" | "refused") {
        return Err(pick
            .receipt
            .common
            .reason
            .unwrap_or_else(|| "pick_expired".into()));
    }
    if pick.receipt.common.state != "picked" {
        return Err("pick_state_invalid".into());
    }
    if pick.expired((o.clock)()) {
        return Err("pick_expired".into());
    }
    if feeder_off(home) {
        return Err("kill_switch".into());
    }
    let _tick = super::state::lock(state)?;
    let policy = super::load_policy(&o.policy)?;
    if !(1..TICK_LAUNCH_SECS).contains(&policy.tick_budget_seconds) {
        return Err("invalid tick_budget_seconds".into());
    }
    let started = Instant::now();
    let _deadline = Deadlines {
        work: started + Duration::from_secs(policy.tick_budget_seconds),
        launch: started + Duration::from_secs(TICK_LAUNCH_SECS),
        hard: started + Duration::from_secs(TICK_DEADLINE_SECS),
    }
    .install();

    let judged = decision_for_pick(home, env, o, state, Some(&pick))?;
    let first = &judged["would_start"][0];
    if judged["error"] == true || first.is_null() {
        return Err(judged["reason"]
            .as_str()
            .unwrap_or("pick_not_startable")
            .into());
    }
    if !pick.matches_decision(first) {
        return Err("pick_digest_changed".into());
    }

    let giver = adapter
        .keeper
        .call_before("whoami?fmt=json", None, work_deadline())
        .map_err(|_| "start_giver_unavailable")?;
    let giver = giver["name"].as_str().ok_or("start_giver_unavailable")?;
    let mut card = adapter.pick_card(&pick)?;
    check_source()?;
    pick.begin(state, giver, (o.clock)())?;
    card["chain_pick"] = json!(pick.record_for_run(pick.id()));
    let row = match adapter.launch_pick(home, &card, &pick.input.brief) {
        Ok(row) => row,
        Err(PickFailure::Unsent(reason)) => {
            pick.defer(state, true, &reason)?;
            return Err(reason);
        }
        Err(PickFailure::Refused(reason)) => {
            pick.defer(state, false, &reason)?;
            return Err(reason);
        }
        Err(PickFailure::Uncertain) => return Err("pick_launch_outcome_unknown".into()),
    };
    let run = row["run_id"]
        .as_str()
        .ok_or("pick_launch_outcome_unknown")?;
    let found = adapter.local_pick_admission(&spawner, &pick, &row)?;
    let found = match found {
        Some(found) => found,
        None => adapter
            .recover_pick(&pick)?
            .ok_or("pick_admission_pending")?,
    };
    if found.run != run {
        return Err("pick_admission_conflict".into());
    }
    settle(state, &spawner, &pick, found)
}

fn settle(
    state: &Path,
    spawner: &Path,
    pick: &Saved,
    found: PickAdmission,
) -> Result<Value, String> {
    if found.local {
        chain_record::write(spawner, &pick.record_for_run(&found.run))
            .map_err(|_| "pick run receipt write failed")?;
    }
    pick.link(
        state,
        &found.run,
        &found.computer,
        !found.local && !found.has_pick,
    )
}
