//! The keeper and run reads of one tick, before admission is decided.
use super::*;
use pg_worker_core::{
    host_profile::HostProfile,
    settings_receipt::{Reading, Receipt, MODEL, MODEL_KEY, POLICY, PROFILE},
};

/// Read the ready work and the runs, decide, and add the rows the reads held back.
pub(super) fn decision(home: &Path, env: &Env, o: &Options, state: &Path) -> Result<Value, String> {
    let off = feeder_off(home);
    let (mut policy, policy_text) = policy_with_text(&o.policy)?;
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
    let parked = selection::prepare_prerequisites(&mut ready, &snapshot, "plangraph")?;
    let (admitted, no_spec) = super::with_spec_write_sets(&ready, &o.repo);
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
    if (!o.dry || o.record_shadow) && row["host"].is_string() {
        let host = row["host"].as_str().unwrap_or_default();
        let now = (o.clock)();
        let mut loads = row
            .get("settings_loads")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        loads.push(json!(Receipt::new(
            MODEL,
            host,
            now,
            vec![Reading::new(
                MODEL_KEY,
                super::super::launch_text::writer_model()
            ),]
        )));
        if !o.policy_by_hand || o.policy == o.repo.join(POLICY) {
            let values = crate::settings_page::feeder_policy_values(&policy_text, host);
            loads.push(json!(Receipt::new(POLICY, host, now, values)));
        }
        row["settings_loads"] = json!(loads);
    }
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
    Ok(row)
}

pub(super) fn profile_load(profile: &HostProfile, now: i64) -> Receipt {
    let mut values = Vec::new();
    if let Some(limit) = profile.writer_limit() {
        let key = if profile.writer_places.is_some() {
            "writer_places"
        } else {
            "max_writers"
        };
        values.push(Reading::new([key], limit));
    }
    if let Some(slots) = profile.pool_slots {
        values.push(Reading::new(["pool_slots"], slots));
    }
    Receipt::new(PROFILE, &profile.host, now, values)
}
