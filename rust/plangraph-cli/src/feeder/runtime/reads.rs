//! The keeper and run reads of one tick, before admission is decided.
use super::*;

/// Read the ready work and the runs, decide, and add the rows the reads held back.
pub(super) fn decision(home: &Path, env: &Env, o: &Options, state: &Path) -> Result<Value, String> {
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
    // A controller goes on with the workers' readings; it stands aside only when it sees no worker.
    let mut controller = false;
    if let Some(host) = host {
        if sources::non_writer_host(home, host, &policy)? {
            if !sources::has_other_writer(home, host, &policy)? {
                return Ok(json!({"decision":"excluded","reason":"non_writer_host",
                                 "host":canonical_host(host, &policy),"refusals":[]}));
            }
            controller = true;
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
    let parked = selection::prepare_prerequisites(&mut ready, &snapshot, "plangraph")?;
    let (admitted, no_spec) = super::with_spec_write_sets(&ready, &o.repo);
    let pick_policy = (o.trial_pick && !o.readback).then(|| policy.clone());
    let mut row = decide(
        home,
        env,
        o,
        state,
        policy,
        local.as_deref(),
        off,
        controller,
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
    if let Some(policy) = &pick_policy {
        picks::observe(
            &mut row,
            home,
            state,
            o.pick_observed,
            o.clock,
            Some(&picks::Tick {
                env,
                repo: &o.repo,
                rules: &o.rules,
                ready: &admitted,
                snapshot: &snapshot,
                policy,
                keeper: &keeper,
            }),
        );
    }
    Ok(row)
}
