//! The keeper and run reads of one tick, before admission is decided.
use super::*;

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
    if !o.dry || o.record_shadow {
        let reports = settings_loads(env, o, &row, &policy_text);
        if !reports.is_empty() {
            let mut loads = row["settings_loads"].take();
            if !loads.is_array() {
                loads = json!([]);
            }
            if let Some(loads) = loads.as_array_mut() {
                loads.extend(reports.into_iter().map(|report| json!(report)));
            }
            row["settings_loads"] = loads;
        }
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

/// Take receipts from the exact catalogue and policy loaded by this tick.
fn settings_loads(
    env: &Env,
    options: &Options,
    tick: &Value,
    policy: &str,
) -> Vec<pg_worker_core::settings_report::Load> {
    use super::super::launch_text::{catalog, CATALOG_TEXT};
    use pg_worker_core::settings_report::capture;
    let (Some(host), Some(words)) = (tick["host"].as_str(), crate::settings_page::words(env))
    else {
        return vec![];
    };
    let now = (options.clock)();
    let report = |file, text, json| capture(file, text, json, host, now, interval(), &words);
    // An explicit override is a different file, so it cannot answer for the shipped policy.
    let policy = (!options.policy_by_hand
        || options.policy == options.repo.join("deploy/feeder/policy.toml"))
    .then(|| report("deploy/feeder/policy.toml", policy, None))
    .flatten();
    [
        report("catalog/ai-registry.json", CATALOG_TEXT, Some(catalog())),
        policy,
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The profile used for the scheduled feeder capacity assessment of this computer.
pub(super) fn profile_load(
    env: &Env,
    host: &str,
    now: i64,
    text: &str,
) -> Option<pg_worker_core::settings_report::Load> {
    pg_worker_core::settings_report::capture(
        "configuration/hosts/example-host.toml",
        text,
        None,
        host,
        now,
        interval(),
        &crate::settings_page::words(env)?,
    )
}

/// The period of this program's scheduled tick.
fn interval() -> i64 {
    pg_worker_core::settings_report::timer_seconds(include_str!(
        "../../../../../deploy/systemd/pg-feeder.timer"
    ))
}
