//! Explicit authorization of a single trial pick.
use super::{decision_for_pick, Options};
use crate::feeder::{
    adapters::{claim_env, Adapters, Env, Keeper, Transport},
    deadline::{check_source, work_deadline, Deadlines},
    live,
    picks::{
        self, OwnerPick, PickAdmission, PickFailure, Saved, NOT_STARTED, PREPARING_DISPATCH,
        REFUSAL_PENDING_OWNER, WITHDRAWING_DISPATCH,
    },
    places, start_record, TICK_DEADLINE_SECS, TICK_LAUNCH_SECS,
};
use pg_worker_core::{
    host_launch::feeder_off,
    run::chain_record::{PICK_NOT_STORED, SUPERVISOR_START_FAILED},
};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// Report the admission or refusal of the coordinator's named pick.
pub(super) fn run(home: &Path, env: &Env, o: &Options, state: &Path, id: &str) -> i32 {
    let row = match start(home, env, o, state, id) {
        Ok(answer) => json!({"decision":"started_pick", "run":answer}),
        Err(reason) => json!({"decision":"refused", "reason":reason, "pick_id":id, "error":true}),
    };
    println!("{row}");
    super::state::exit_code(&row)
}

/// Authorize a waiting pick once, then settle it from its owner's receipts.
fn start(home: &Path, env: &Env, o: &Options, state: &Path, id: &str) -> Result<Value, String> {
    let started = Instant::now();
    let launch = started + Duration::from_secs(TICK_LAUNCH_SECS);
    let deadlines = Deadlines {
        work: launch,
        launch,
        hard: started + Duration::from_secs(TICK_DEADLINE_SECS),
    };
    let _deadline = deadlines.install();
    if !pg_worker_core::run::record::valid_run_id(id) || !state.is_dir() {
        return Err(PICK_NOT_STORED.into());
    }
    let _guard = picks::lock(state)?;
    let mut pick = Saved::read(state, id)?.ok_or(PICK_NOT_STORED)?;
    if matches!(
        pick.receipt.common.state.as_str(),
        "expired" | "refused" | NOT_STARTED
    ) {
        return Err(pick
            .receipt
            .common
            .reason
            .unwrap_or_else(|| "pick_expired".into()));
    }
    let _tick = super::state::lock(state)?;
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
        if adapter.pick_holds_claim(&spawner, &pick, &answer)? {
            return Ok(answer);
        }
        return Err("This pick has already started.".into());
    }
    if matches!(
        pick.receipt.common.state.as_str(),
        PREPARING_DISPATCH | WITHDRAWING_DISPATCH | "withdrawing"
    ) {
        pick.withdraw_unsent(state, (o.clock)())?;
        pick.not_started(state, (o.clock)())?;
        return Err(NOT_STARTED.into());
    }
    if pick.receipt.common.state == REFUSAL_PENDING_OWNER {
        return settle_refusal(state, &spawner, &adapter, &mut pick, o.clock);
    }
    if pick.receipt.common.state == "dispatching" {
        // A missing reply cannot authorize a second dispatch.
        let expired = (o.clock)() >= pick.receipt.detail.expires.timestamp();
        let owner = if expired {
            pick.lock_owner(&spawner)?
        } else {
            None
        };
        return match adapter.recover_pick(&spawner, &pick)? {
            OwnerPick::Found(found) => settle(state, &mut pick, found, (o.clock)()),
            OwnerPick::Missing if owner.is_some() => {
                pick.not_started(state, (o.clock)())?;
                Err(NOT_STARTED.into())
            }
            _ => Err("pick_launch_outcome_unknown".into()),
        };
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
    live::Setting::require_trial(home)?;
    let policy = super::load_policy(&o.policy)?;
    if !(1..TICK_LAUNCH_SECS).contains(&policy.tick_budget_seconds) {
        return Err("invalid tick_budget_seconds".into());
    }
    let _work_window = Deadlines {
        work: started + Duration::from_secs(policy.tick_budget_seconds),
        ..deadlines
    }
    .install();

    let project = pick
        .keys()
        .next()
        .and_then(|key| key.split_once(':'))
        .ok_or("pick_state_invalid")?
        .0;
    check_claim_login(&adapter.keeper, project)?;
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

    let reading = claim_env(env);
    let giver = (Keeper { env: &reading })
        .call_before("whoami?fmt=json", None, work_deadline())
        .map_err(|_| "start_giver_unavailable")?;
    let giver = giver["name"].as_str().ok_or("start_giver_unavailable")?;
    let mut card = adapter.pick_card(&pick)?;
    check_source()?;
    let at = (o.clock)();
    let status = pick.status_path()?.to_owned();
    pick.begin(state, giver, at, &card["batch_steps"])?;
    start_record::start(
        state,
        at,
        &status,
        json!({
            "computer": judged["host"],
            "items": card["item_keys"],
            "reason": "authorized trial pick",
            "pick_attempt": pick.receipt.common.attempt,
            "pick_id": pick.id(),
            "live_setting_hold": "setting_off",
            "estimate_tokens": policy.estimate_tokens,
        }),
    )?;
    card["chain_pick"] = json!(pick.record_for_run(pick.id()));
    card["pick_digest"] = json!(pick.digest());
    let row = match adapter.launch_pick(home, &card, &mut pick) {
        Ok(row) => row,
        Err(PickFailure::Unsent(reason)) => {
            pick.withdraw_unsent(state, (o.clock)())?;
            pick.defer(state, true, pg_worker_core::run::chain_record::PICK_REASON)?;
            return Err(reason);
        }
        Err(PickFailure::Refused(reason)) => {
            pick.remember_refusal(state, &reason)?;
            return settle_refusal(state, &spawner, &adapter, &mut pick, o.clock);
        }
        Err(PickFailure::Uncertain) => return Err("pick_launch_outcome_unknown".into()),
    };
    let run = matches!(
        row["status"].as_str(),
        Some("running" | "completed" | "succeeded")
    )
    .then(|| row["run_id"].as_str())
    .flatten();
    let found = if run.is_some() {
        adapter.local_pick_admission(&spawner, &pick, &row)?
    } else {
        None
    };
    let found = match found {
        Some(found) => found,
        None => match adapter.recover_pick(&spawner, &pick)? {
            OwnerPick::Found(found) => found,
            _ => return Err("pick_admission_pending".into()),
        },
    };
    if run.is_some_and(|run| found.run != run) {
        return Err("pick_admission_conflict".into());
    }
    settle(state, &mut pick, found, (o.clock)())
}

/// Ask Keeper about the same login that the local launcher and daemon use.
fn check_claim_login(keeper: &impl Transport, project: &str) -> Result<(), String> {
    let principal = keeper
        .call_before("whoami?fmt=json", None, work_deadline())
        .map_err(|_| "Keeper could not verify the local spawner login.")?;
    if matches!(principal["role"].as_str(), Some("l1" | "worker"))
        && principal["projects"]
            .as_array()
            .is_some_and(|projects| projects.iter().any(|name| name == project))
    {
        Ok(())
    } else {
        Err("The local spawner login does not have permission to claim this item.".into())
    }
}

/// Reconcile a saved refusal, recording the result before moving the receipt out of recovery.
fn settle_refusal(
    state: &Path,
    spawner: &Path,
    adapter: &Adapters<'_, Keeper<'_>>,
    pick: &mut Saved,
    clock: fn() -> i64,
) -> Result<Value, String> {
    let reason = pick
        .receipt
        .common
        .reason
        .clone()
        .ok_or("pick_state_invalid")?;
    let Ok(Some(_owner)) = pick.lock_owner(spawner) else {
        return Err(reason);
    };
    match adapter.recover_pick(spawner, pick) {
        Ok(OwnerPick::Found(found)) => return settle(state, pick, found, clock()),
        Ok(OwnerPick::Missing) => {
            let at = clock();
            start_record::result(state, at, pick.status_path()?, Err(&reason))?;
            if at >= pick.receipt.detail.expires.timestamp() {
                pick.not_started(state, at)?;
                return Err(NOT_STARTED.into());
            }
            pick.defer(state, false, &reason)?;
        }
        Ok(OwnerPick::Pending) => (),
        Err(error) if error == "pick_admission_unavailable" => (),
        Err(error) => return Err(error),
    }
    Err(reason)
}

/// Record the owner-verified result before settling the pick receipt or linking the run.
fn settle(state: &Path, pick: &mut Saved, found: PickAdmission, at: i64) -> Result<Value, String> {
    if !found.started {
        let reason = SUPERVISOR_START_FAILED;
        start_record::verified_unstarted(state, at, pick.status_path()?, &found.run, reason)?;
        pick.defer_unstarted(state, found.run, reason)?;
        return Err(reason.into());
    }
    start_record::result(
        state,
        at,
        pick.status_path()?,
        Ok(&json!({"run_id":found.run,"status":"started"})),
    )?;
    pick.link(state, &found.run, &found.computer)
}
