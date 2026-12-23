//! Thin I/O adapter. No selection logic belongs here; these calls can become activities.
use super::adapters::{Adapters, Env, Keeper, Transport};
use super::deadline::{check_source, source_deadline, Deadlines, DEADLINE};
use super::notices::NoticeKind;
use super::{backoff, capacity, sources, *};
use pg_worker_core::host_launch::feeder_off;
use std::fs;

mod capacity_line;
use capacity_line::capacity_line;
mod command;
#[cfg(test)]
use command::options;
pub use command::{run, run_mechanical_tick};
mod placement_record;
mod state;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub(super) struct Options {
    pub(super) dry: bool,
    pub(super) readback: bool,
    pub(super) record_shadow: bool,
    started: Option<Instant>,
    live: bool,
    policy: PathBuf,
    facts: PathBuf,
    rules: PathBuf,
    repo: PathBuf,
    /// Where `--live-facts` reads the kernel counters; tests point it at a fixture.
    pub(super) proc: PathBuf,
    /// Opens `<proc>/pressure/cpu`; tests inject an error here.
    pub(super) open_psi: capacity::OpenPsi,
    clock: fn() -> i64,
    pub(super) disk_usage: fn(&Path) -> std::io::Result<u64>,
    local_quota: sources::LocalQuota,
    landing_backlog: fn(&Path, &Env, Option<usize>) -> backlog::Backlog,
}
/// Load the configured feeder policy for both launches and manual proposals.
pub(super) fn load_policy(path: &Path) -> Result<Policy, String> {
    toml::from_str(&fs::read_to_string(path).map_err(|_| "policy unreadable")?)
        .map_err(|_| "invalid policy".into())
}

fn decision(home: &Path, env: &Env, o: &Options, state: &Path) -> Result<Value, String> {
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
    if let Some(host) = host {
        if sources::non_writer_host(home, host, &policy)? {
            return Ok(json!({"decision":"excluded","reason":"non_writer_host",
                             "host":canonical_host(host, &policy),"refusals":[]}));
        }
    }
    let keeper = Keeper { env };
    let mut ready = super::form::ready(&keeper)?;
    validate_ready(&ready)?;
    let (running, snapshot) = sources::runs(env, &o.repo, &ready, state, home, o.dry || off)?;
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
    Ok(row)
}

/// Everything after the keeper and run reads. `--live-facts` derives the writer limit from the
/// RAM budget of a live sample; `--facts` keeps the limit the policy lists. Both refuse a host
/// the policy does not list by name, in `admit`.
#[allow(clippy::too_many_arguments)]
fn decide(
    home: &Path,
    env: &Env,
    o: &Options,
    state: &Path,
    mut policy: Policy,
    local: Option<&str>,
    off: bool,
    ready: &Value,
    running: &[Run],
    keeper: Option<&dyn Transport>,
) -> Result<Value, String> {
    let host = sources::host_override(env).or(local);
    let now = (o.clock)();
    let (sample, measured, windows_error) = if o.live {
        let host = host.ok_or("live capacity requires a configured host name")?;
        let disk_root = state.ancestors().find(|path| path.is_dir()).unwrap_or(home);
        let (sample, measured, error) =
            capacity::sample(host, disk_root, env, o, &policy, state, now)?;
        (sample, Some(measured), error)
    } else {
        let sample = serde_json::from_value(sources::read_json(&o.facts)?)
            .map_err(|_| "invalid host facts")?;
        (sample, None, None)
    };
    let sources::TickFacts {
        outcome,
        windows,
        accounts,
    } = sources::facts(
        env,
        &o.repo,
        sample,
        running,
        home,
        &policy,
        local,
        now,
        off,
        o.local_quota,
    )?;
    let (mut facts, stale_quota) = match outcome {
        sources::FactsOutcome::Ready(facts) => (facts, None),
        sources::FactsOutcome::QuotaStale { reason, facts } => (facts, Some(reason)),
    };
    // The cap is chosen by the name the facts came with, then held under the computer's one name.
    let name = canonical_host(&facts.host, &policy);
    if let Some(cap) = writer_limit(&facts.host, &policy) {
        policy.max_writers.insert(name.clone(), cap);
    }
    facts.host = name;
    let bookings = quota::booked::active_limits(home, env, now);
    let best_fresh = accounts
        .iter()
        .filter(|(name, _)| {
            !bookings
                .as_ref()
                .is_ok_and(|limits| limits.accounts.contains_key(*name))
        })
        .filter_map(|(_, account)| account.fresh)
        .reduce(f64::max);
    let all_fresh_booked =
        best_fresh.is_none() && accounts.values().any(|account| account.fresh.is_some());
    let booked_until = bookings
        .as_ref()
        .ok()
        .and_then(|limits| limits.native_until);
    facts.quota_remaining_percent = if all_fresh_booked {
        None
    } else {
        best_fresh.or(facts.quota_remaining_percent)
    };
    let kill_switch_ignored = o.dry && facts.kill_switch;
    if o.dry {
        facts.kill_switch = false;
    }
    if let Some(keeper) = keeper {
        facts.fleet = attempts::read(keeper, &facts.host, &policy, now)?;
        check_source()?;
    }
    // Every ready item reports its budget, a family-paused one included.
    let keys: Vec<String> = ready["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["key"].as_str().map(str::to_owned))
        .collect();
    let mut filtered = ready.clone();
    let family_skips = attempts::skip_barren(&mut filtered, &facts.fleet);
    // Dry and live ticks judge the start budget from the same Keeper projection.
    let budget = match keeper.map(backoff::inspect) {
        Some(Err(error)) if error == DEADLINE => return Err(error),
        budget => budget,
    };
    check_source()?;
    let budget_skips = match &budget {
        Some(Ok(view)) => backoff::filter(&mut filtered, view),
        _ => Vec::new(),
    };
    let ready = &filtered;
    let candidate = pick_batch(ready, running, &policy);
    let eligible = !candidate.is_empty();
    let configured_cap = writer_limit(&facts.host, &policy);
    let measurement = if let Some(measured) = measured {
        let free_ram_bytes = facts.free_ram_bytes;
        let limits = capacity::live_limits(&o.repo, &facts.host, &policy, running)?;
        let budget = capacity::apply(&mut facts, &mut policy, measured.cpu, limits)?;
        Some(capacity_line(
            &facts,
            free_ram_bytes,
            &policy,
            measured,
            &budget,
            limits,
        ))
    } else {
        None
    };
    let mut notices = BTreeMap::new();
    if let Some(error) = windows_error {
        notices.insert(
            NoticeKind::WindowsRamLiveProbe,
            format!("windows_ram_live_probe: {error}"),
        );
    }
    let incomplete_quota = accounts.values().any(|account| account.incomplete);
    if incomplete_quota
        || (!all_fresh_booked
            && facts
                .quota_remaining_percent
                .is_none_or(|q| !(0.0..=100.0).contains(&q)))
    {
        notices.insert(
            NoticeKind::QuotaStale,
            stale_quota.unwrap_or_else(|| {
                if incomplete_quota {
                    "quota_stale: incomplete Codex account observations".into()
                } else {
                    "quota_stale: no usable Codex observation".into()
                }
            }),
        );
    }
    if let Err(error) = bookings {
        notices.insert(
            NoticeKind::QuotaBookingUnreadable,
            format!("quota_booking_unreadable: {error}"),
        );
    }
    let mut reasons = refusals(&facts, &policy, None);
    if (booked_until.is_some() || all_fresh_booked)
        && !reasons.iter().any(|reason| reason == "provider_quota")
    {
        reasons.push("provider_quota".into());
    }
    if let Some((reason, factor)) = reasons
        .iter_mut()
        .find(|reason| *reason == "max_writers")
        .zip(
            measurement
                .as_ref()
                .and_then(|row| row["place_refusal"].as_str()),
        )
    {
        *reason = factor.into();
    }
    if o.readback || o.record_shadow {
        if let Some(keeper) = keeper {
            match keeper.call("whoami?fmt=json", None) {
                Ok(principal) => {
                    let role = principal["role"].as_str().unwrap_or("unknown");
                    let name = principal["name"].as_str().unwrap_or("unknown");
                    if !matches!(role, "l1" | "worker") {
                        reasons.push(format!("keeper_principal:{name}:{role}"));
                    }
                }
                Err(error) if error == DEADLINE => return Err(error),
                Err(error) => reasons.push(format!("keeper_principal_unavailable: {error}")),
            }
        }
    }
    if let Some(Err(error)) = &budget {
        reasons.push(format!("feeder_backoff_unavailable: {error}"));
    }
    check_source()?;
    let backlog = (o.landing_backlog)(&o.repo, env, policy.landing_backlog_max);
    if let Some(reason) = &backlog.refusal {
        reasons.push(reason.clone());
    }
    let placement = placement_record::read(home, env, now, Some(running), &policy);
    match placement["winner"].as_str() {
        Some(winner) if !same_host(winner, &facts.host, &policy) => {
            reasons.push("another_host_ranked_first".into());
        }
        None if placement["evaluated"] == true => reasons.push("shared_placement_refused".into()),
        _ => (),
    }
    let decorate = |mut row: Value| {
        placement_record::attach(&mut row, &placement);
        if kill_switch_ignored {
            row["kill_switch_ignored"] = json!(true);
        }
        if let Some(measurement) = measurement {
            row["capacity"] = measurement;
        }
        // Every tick row names its host so the decision log line stands alone.
        row["host"] = json!(facts.host);
        row["notices"] = json!(notices.values().collect::<Vec<_>>());
        row["notice_kinds"] = json!(notices.keys().collect::<Vec<_>>());
        row["limits"] = json!({
            "configured_writer_cap": configured_cap,
            "provider_quota_remaining_percent": facts.quota_remaining_percent,
            "provider_quota_floor_percent": policy.quota_floor_percent,
            "provider_quota_best_fresh_account_percent": best_fresh,
            "provider_limit_until": booked_until,
            "landing_backlog": backlog,
        });
        if let Some(Ok(view)) = &budget {
            row["backoff"] = backoff::report(&keys, view, &row);
        }
        if !family_skips.is_empty() || !budget_skips.is_empty() {
            let mut skipped = row["skipped"].as_array().cloned().unwrap_or_default();
            skipped.extend(family_skips);
            skipped.extend(budget_skips);
            row["skipped"] = json!(skipped);
        }
        if o.live && !o.dry && !off {
            let ready = || {
                let implementations = ready["items"].as_array().map_or(0, Vec::len);
                let reviews = keeper
                    .and_then(|keeper| {
                        keeper
                            .call_before("snapshot?fmt=json", None, source_deadline())
                            .ok()
                    })
                    .map_or(0, |snapshot| super::pool::ready_reviews(&snapshot, running));
                implementations + reviews
            };
            let started = row["slots"].as_u64().unwrap_or(0);
            match super::pool::record_pace(state, &windows, running, ready, started, now) {
                Ok(Some(sample)) => row["codex_pool"] = sample,
                Ok(None) => {}
                Err(error) => row["codex_pool_sample_error"] = json!(error.kind().to_string()),
            }
        }
        row
    };
    if !eligible || !reasons.is_empty() {
        let reason = reasons.first().map_or("no_eligible_item", String::as_str);
        let mut row = json!({
            "decision":if eligible {"refused"} else {"idle"},"reason":reason,"refusals":reasons
        });
        if o.dry && eligible {
            row["first_refused"] = dry_decision::refused(&candidate, &facts.host, reason);
        }
        return Ok(decorate(row));
    }
    let rules = fs::read_to_string(&o.rules).map_err(|_| "house rules unreadable")?;
    let reviews = home.join(".local/share/plangraph/handoffs/plan-order/reviews");
    let row = tick(
        ready,
        running,
        &facts,
        &policy,
        &rules,
        &o.repo.to_string_lossy(),
        &reviews.to_string_lossy(),
        o.dry,
        &mut Adapters {
            keeper: Keeper { env },
            env,
            repo: o.repo.clone(),
            state: state.into(),
            host: facts.host.clone(),
        },
    );
    Ok(decorate(row))
}

#[cfg(all(test, unix))]
mod deadline_tests;
#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod tests;
