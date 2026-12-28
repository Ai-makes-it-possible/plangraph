//! Explicit authorization of a single trial pick.
use super::{decision_for_pick, Options};
use crate::feeder::{
    adapters::{claim_env, spawner_env, Adapters, Env, Keeper, Transport, CLAIM_TOKEN},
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
    run::{chain_record::PICK_NOT_STORED, record::run_dir, record_file::read_json},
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
        Err(refusal) => refusal.reply(id),
    };
    println!("{row}");
    super::state::exit_code(&row)
}

enum StartRefusal {
    Reason(String),
    DispatchUnknown {
        run: Option<String>,
        wait: Option<String>,
    },
}

impl From<String> for StartRefusal {
    fn from(reason: String) -> Self {
        Self::Reason(reason)
    }
}

impl From<&str> for StartRefusal {
    fn from(reason: &str) -> Self {
        Self::Reason(reason.into())
    }
}

impl StartRefusal {
    /// Read the present wait from the exact run bound by the owner's pick and admission receipts.
    fn unknown(spawner: &Path, found: Option<PickAdmission>) -> Self {
        let run = found.map(|found| found.run);
        let wait = run.as_deref().and_then(|run| {
            let path = run_dir(spawner, run).ok()?.join("record.json");
            let record = read_json(&path).ok()?;
            if record["run_id"] == run && record["ended"].is_null() {
                record["capacity_wait"]["reason"]
                    .as_str()
                    .map(pg_worker_core::redact::redact)
            } else {
                None
            }
        });
        Self::DispatchUnknown { run, wait }
    }

    /// Keep the existing refusal code while exposing the owner and safe retry when uncertain.
    fn reply(self, id: &str) -> Value {
        let refusal =
            |reason| json!({"decision":"refused", "reason":reason, "pick_id":id, "error":true});
        match self {
            Self::Reason(reason) => refusal(reason),
            Self::DispatchUnknown { run, wait } => {
                let mut row = refusal("pick_launch_outcome_unknown".into());
                row["retry_safe"] = json!(true);
                if let Some(run) = run {
                    row["run_id"] = json!(run);
                }
                if let Some(wait) = wait {
                    row["wait_reason"] = json!(wait);
                }
                row
            }
        }
    }
}

/// Authorize a waiting pick once, then settle it from its owner's receipts.
fn start(
    home: &Path,
    env: &Env,
    o: &Options,
    state: &Path,
    id: &str,
) -> Result<Value, StartRefusal> {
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
            .unwrap_or_else(|| "pick_expired".into())
            .into());
    }
    let _tick = super::state::lock(state)?;
    let spawner = places::spawner_state(env, home);
    let adapters = |env| Adapters {
        keeper: Keeper { env },
        env,
        repo: o.repo.clone(),
        state: state.into(),
        host: String::new(),
        gate: None,
    };
    let adapter = adapters(env);

    if let Some(answer) = pick.answer(state)? {
        return Ok(replay(&adapter, &spawner, &pick, answer)?);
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
        return Ok(settle_refusal(
            state, &spawner, &adapter, &mut pick, o.clock,
        )?);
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
            OwnerPick::Found(found) if found.settleable() => Ok(settle_recovered(
                state,
                &spawner,
                &adapter,
                &mut pick,
                found,
                (o.clock)(),
            )?),
            OwnerPick::Found(found) => Err(StartRefusal::unknown(&spawner, Some(found))),
            OwnerPick::Missing if owner.is_some() => {
                pick.finish_missing_dispatch(state, (o.clock)())?;
                Err(NOT_STARTED.into())
            }
            _ => Err(StartRefusal::unknown(&spawner, None)),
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
    let claiming = spawner_env(env, work_deadline())?;
    check_claim_login(env, &claiming, project)?;
    // The decision uses the fleet reader for inventory and the same spawner login for backoff.
    let mut decision_env = env.clone();
    decision_env.insert(CLAIM_TOKEN.into(), claiming["PG_TOKEN_FILE"].clone());
    let judged = decision_for_pick(home, &decision_env, o, state, Some(&pick))?;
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

    let giver = (Keeper { env })
        .call_before("whoami?fmt=json", None, work_deadline())
        .map_err(|_| "start_giver_unavailable")?;
    let giver = giver["name"].as_str().ok_or("start_giver_unavailable")?;
    let mut card = adapter.pick_card(&pick)?;
    check_source().map_err(String::from)?;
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
    let launcher = adapters(&claiming);
    let row = match launcher.launch_pick(home, &card, &mut pick) {
        Ok(row) => row,
        Err(PickFailure::Unsent(reason)) => {
            pick.withdraw_unsent(state, (o.clock)())?;
            pick.defer(state, true, pg_worker_core::run::chain_record::PICK_REASON)?;
            return Err(reason.into());
        }
        Err(PickFailure::Refused(reason)) => {
            pick.remember_refusal(state, &reason)?;
            return Ok(settle_refusal(
                state, &spawner, &adapter, &mut pick, o.clock,
            )?);
        }
        Err(PickFailure::Uncertain) => {
            let found = match adapter.recover_pick(&spawner, &pick) {
                Ok(OwnerPick::Found(found)) => Some(found),
                _ => None,
            };
            return Err(StartRefusal::unknown(&spawner, found));
        }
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
            OwnerPick::Found(found) if run.is_none_or(|run| found.run == run) => {
                if found.settleable() {
                    return Ok(settle_recovered(
                        state,
                        &spawner,
                        &adapter,
                        &mut pick,
                        found,
                        (o.clock)(),
                    )?);
                }
                return Err(StartRefusal::unknown(&spawner, Some(found)));
            }
            OwnerPick::Found(_) => return Err("pick_admission_conflict".into()),
            _ => return Err("pick_admission_pending".into()),
        },
    };
    if run.is_some_and(|run| found.run != run) {
        return Err("pick_admission_conflict".into());
    }
    if !found.settleable() {
        return Err(StartRefusal::unknown(&spawner, Some(found)));
    }
    Ok(settle(state, &mut pick, found, (o.clock)())?)
}

/// Ask Keeper about the same login that the local launcher and daemon use.
fn check_claim_login(env: &Env, claiming: &Env, project: &str) -> Result<(), String> {
    let principal = (Keeper { env: claiming })
        .call_before("whoami?fmt=json", None, work_deadline())
        .map_err(|_| "Keeper could not verify the local spawner login.")?;
    let name = principal["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .ok_or("Keeper could not verify the local spawner login.")?;
    if env.get(CLAIM_TOKEN).is_some_and(|path| !path.is_empty()) {
        let configured = claim_env(env);
        if configured.get("PG_TOKEN_FILE") != claiming.get("PG_TOKEN_FILE") {
            let feeder = (Keeper { env: &configured })
                .call_before("whoami?fmt=json", None, work_deadline())
                .map_err(|_| "Keeper could not verify the feeder worker login.")?;
            if feeder["name"] != name {
                return Err("The feeder and the local spawner are configured with different Keeper worker logins.".into());
            }
        }
    }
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
        Ok(OwnerPick::Found(found)) if found.settleable() => {
            return settle_recovered(state, spawner, adapter, pick, found, clock())
        }
        Ok(OwnerPick::Missing) => {
            let at = clock();
            if at >= pick.receipt.detail.expires.timestamp() {
                pick.finish_missing_dispatch(state, at)?;
                return Err(NOT_STARTED.into());
            }
            start_record::verified_unstarted(state, at, pick.status_path()?, None, &reason)?;
            pick.defer(state, false, &reason)?;
        }
        Ok(OwnerPick::Pending | OwnerPick::Found(_)) => (),
        Err(error) if error == "pick_admission_unavailable" => (),
        Err(error) => return Err(error),
    }
    Err(reason)
}

/// Only acknowledge a saved start while Keeper still holds the owner's exact epoch.
fn replay(
    adapter: &Adapters<'_, Keeper<'_>>,
    spawner: &Path,
    pick: &Saved,
    answer: Value,
) -> Result<Value, String> {
    if adapter.pick_holds_claim(spawner, pick, &answer)? {
        Ok(answer)
    } else {
        Err("This pick has already started.".into())
    }
}

/// Persist the owner outcome, then apply the same replay check as a saved answer.
fn settle_recovered(
    state: &Path,
    spawner: &Path,
    adapter: &Adapters<'_, Keeper<'_>>,
    pick: &mut Saved,
    found: PickAdmission,
    at: i64,
) -> Result<Value, String> {
    let answer = settle(state, pick, found, at)?;
    replay(adapter, spawner, pick, answer)
}

/// Record the owner-verified result before settling the pick receipt or linking the run.
fn settle(state: &Path, pick: &mut Saved, found: PickAdmission, at: i64) -> Result<Value, String> {
    pick.settle(state, found, at)?
        .ok_or_else(|| pg_worker_core::run::chain_record::SUPERVISOR_START_FAILED.into())
}
