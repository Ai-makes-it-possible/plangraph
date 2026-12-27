//! The keeper and run reads of one tick, before admission is decided.
use super::*;

/// Read the ready work and the runs, decide, and add the rows the reads held back.
pub(super) fn decision(home: &Path, env: &Env, o: &Options, state: &Path) -> Result<Value, String> {
    decision_for_pick(home, env, o, state, None)
}

/// Decide from the latest Keeper memory, narrowing a named launch to the saved roster.
pub(super) fn decision_for_pick(
    home: &Path,
    env: &Env,
    o: &Options,
    state: &Path,
    named: Option<&picks::Saved>,
) -> Result<Value, String> {
    let off = feeder_off(home);
    let mut policy = load_policy(&o.policy)?;
    if !(1..TICK_LAUNCH_SECS).contains(&policy.tick_budget_seconds) {
        return Err("invalid tick_budget_seconds".into());
    }
    let _deadline = o.started.map(|start| {
        Deadlines {
            work: start + Duration::from_secs(policy.tick_budget_seconds),
            launch: start + Duration::from_secs(TICK_LAUNCH_SECS),
            hard: start + Duration::from_secs(TICK_DEADLINE_SECS),
        }
        .install()
    });
    if !o.repo.is_absolute() {
        return Err("repo must be an absolute checkout path".into());
    }
    let local = sources::registry_policy(home, &mut policy)?;
    let host = sources::host_override(env).or(local.as_deref());
    let computer = host.map(|host| canonical_host(host, &policy));
    if let Some(host) = host {
        if sources::non_writer_host(home, host, &policy)? {
            return Ok(json!({"decision":"excluded","reason":"non_writer_host",
                             "host":canonical_host(host, &policy),"refusals":[]}));
        }
    }
    let sources::Inventory {
        runs: running,
        mut ready,
        snapshot,
        writers_unread,
    } = sources::runs(
        env,
        &o.repo,
        state,
        home,
        o.dry || off,
        // A dry tick that records nothing stores nothing either.
        !o.dry || o.record_shadow,
        computer.as_deref().map(|computer| (computer, &policy)),
    )?;
    let claiming = claim_env(env);
    let keeper = Logins::new(env, &claiming);
    let picking = o.trial_pick;
    if picking || named.is_some() {
        policy.batch_max_items = 1;
    }
    let snapshot = if named.is_some() {
        keeper.call("snapshot?fmt=json", None)?
    } else {
        snapshot
    };
    let inventory = selection::Prerequisites::read(&snapshot)?;
    if let Some(pick) = named {
        pick.validate(&o.repo, &inventory)?;
        ready["items"]
            .as_array_mut()
            .expect("validated items")
            .retain(|row| pick.keys().any(|key| row["key"] == key));
        if !pick.matches_ready(&ready, &inventory) {
            return Err("item_changed".into());
        }
    }
    let parked = inventory.filter(&mut ready, "plangraph");
    let (mut admitted, no_spec) = super::with_spec_write_sets(&ready, &o.repo);
    if picking {
        admitted["items"]
            .as_array_mut()
            .expect("validated items")
            .retain(|row| picks::eligible_item(&o.repo, &inventory, row).is_some());
    }
    let mut row = decide(
        home,
        env,
        o,
        state,
        policy,
        local.as_deref(),
        off,
        &admitted,
        &running,
        writers_unread,
        Some(&keeper),
    )?;
    if !no_spec.is_empty() {
        let mut skipped = row["skipped"].as_array().cloned().unwrap_or_default();
        skipped.extend(no_spec);
        row["skipped"] = json!(skipped);
    }
    if !parked.is_empty() {
        let mut all = row["parked"].as_array().cloned().unwrap_or_default();
        all.extend(parked);
        row["parked"] = json!(all);
    }
    if picking {
        match picks::record(state, &o.repo, (o.clock)(), &ready, &inventory, &row) {
            Ok(pick) => row["waiting_pick"] = pick,
            Err(error) => row["pick_state_error"] = json!(error),
        }
        // The timer journals stdout, so only the private pick retains the launch inputs.
        picks::omit_inputs(&mut row);
    }
    Ok(row)
}
