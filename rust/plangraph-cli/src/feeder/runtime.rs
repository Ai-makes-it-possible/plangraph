//! Thin I/O adapter. No selection logic belongs here; these calls can become activities.
use super::adapters::{Adapters, Env, Keeper, Transport};
use super::deadline::{check_source, Deadlines};
use super::{backoff, capacity, sources, *};
use pg_worker_core::host_launch::feeder_off;
use state::{append_event, exit_code, lock, raise_no_progress};
use std::fs;

mod capacity_line;
use capacity_line::capacity_line;
mod command;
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
    pub(super) cpu_count: fn() -> std::io::Result<usize>,
    pub(super) disk_usage: fn(&Path) -> std::io::Result<u64>,
    local_quota: sources::LocalQuota,
    landing_backlog: fn(&Path, &Env, Option<usize>) -> backlog::Backlog,
}
fn options(home: &Path, args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        dry: false,
        readback: false,
        record_shadow: false,
        started: None,
        live: false,
        policy: "deploy/feeder/policy.toml".into(),
        facts: home.join(".config/plangraph/feeder-facts.json"),
        rules: "deploy/feeder/house-rules.md".into(),
        repo: std::env::current_dir().map_err(|_| "cwd unavailable")?,
        proc: "/proc".into(),
        open_psi: capacity::open_psi,
        clock: || chrono::Utc::now().timestamp(),
        cpu_count: || std::thread::available_parallelism().map(std::num::NonZeroUsize::get),
        disk_usage: pg_worker_core::disk_runtime::disk_usage,
        local_quota: super::adapters::quota_snapshots,
        landing_backlog: backlog::sample,
    };
    let mut once = false;
    let mut explicit_facts = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--once" => once = true,
            "--dry-run" => o.dry = true,
            "--readback" => o.readback = true,
            "--record-shadow" => o.record_shadow = true,
            "--live-facts" => o.live = true,
            "--policy" | "--facts" | "--house-rules" | "--repo" => {
                let value = PathBuf::from(args.next().ok_or("option requires a path")?);
                match arg.as_str() { "--policy" => o.policy=value, "--facts" => { o.facts=value; explicit_facts = true; },
                    "--house-rules" => o.rules=value, _ => o.repo=value }
            }
            _ => return Err("usage: plangraph feed --once [--dry-run [--record-shadow] | --readback] [--live-facts | --facts PATH] [--policy PATH] [--house-rules PATH] [--repo PATH]".into()),
        }
    }
    if !once {
        return Err("feed requires --once; use the systemd timer for repetition".into());
    }
    if o.live && explicit_facts {
        return Err("--live-facts and --facts are mutually exclusive".into());
    }
    if !o.repo.is_absolute() {
        return Err("repo must be an absolute checkout path".into());
    }
    o.dry |= o.readback;
    if o.record_shadow && (!o.dry || o.readback) {
        return Err("--record-shadow requires --dry-run".into());
    }
    Ok(o)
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
                             "host":host,"refusals":[]}));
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
    let (outcome, windows) = sources::facts(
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
    if let Some(canonical) = policy.host_aliases.get(&facts.host.to_ascii_lowercase()) {
        facts.host.clone_from(canonical);
    }
    let kill_switch_ignored = o.dry && facts.kill_switch;
    if o.dry {
        facts.kill_switch = false;
    }
    if let Some(keeper) = keeper {
        facts.fleet = attempts::read(keeper, &facts.host, &policy, now);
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
    let budget = keeper.map(backoff::inspect);
    check_source()?;
    let budget_skips = match &budget {
        Some(Ok(view)) => backoff::filter(&mut filtered, view),
        _ => Vec::new(),
    };
    let ready = &filtered;
    let eligible = pick(ready, running, &policy).is_some();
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
    let windows_error = windows_error
        .as_deref()
        .filter(|_| o.readback || measured.is_some_and(|sample| sample.windows.is_none()));
    let mut reasons = refusals_with_ram(&facts, &policy, stale_quota.as_deref(), windows_error);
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
        row["limits"] = json!({
            "configured_writer_cap": configured_cap,
            "provider_quota_remaining_percent": facts.quota_remaining_percent,
            "provider_quota_floor_percent": policy.quota_floor_percent,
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
                    .and_then(|keeper| keeper.call("snapshot?fmt=json", None).ok())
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
        return Ok(decorate(json!({
            "decision":if eligible {"refused"} else {"idle"},"reason":reason,"refusals":reasons
        })));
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
