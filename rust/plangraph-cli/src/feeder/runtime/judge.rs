//! What stands against a start, judged on the one set of readings of a tick.

use super::super::deadline::check_source;
use super::*;

/// The host as one reading found it, under the name the facts came with.
pub(in crate::feeder) struct Observed {
    pub(in crate::feeder) facts: HostFacts,
    measured: Option<capacity::Measured>,
    pub(super) windows_error: Option<String>,
    pub(super) stale_quota: Option<String>,
    pub(super) windows: Vec<Value>,
    pub(super) accounts: BTreeMap<String, quota::AccountQuota>,
    pub(super) writer_quota_rows: Option<Value>,
    supplied_quota: Option<f64>,
}

/// Sample this computer, then add its drives, its writers in `runs` and the quota observation.
#[allow(clippy::too_many_arguments)]
pub(in crate::feeder) fn observe(
    o: &Options,
    home: &Path,
    env: &Env,
    state: &Path,
    policy: &Policy,
    local: Option<&str>,
    runs: &[Run],
    now: i64,
    off: bool,
) -> Result<Observed, String> {
    let host = sources::host_override(env).or(local);
    let (sample, measured, windows_error) = if o.live {
        let host = host.ok_or("live capacity requires a configured host name")?;
        let disk_root = state.ancestors().find(|path| path.is_dir()).unwrap_or(home);
        let (sample, measured, error) =
            capacity::sample(host, disk_root, env, o, policy, state, now)?;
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
        writer_quota_rows,
        supplied_quota,
    } = sources::facts(
        env,
        &o.repo,
        sample,
        runs,
        home,
        policy,
        local,
        now,
        off,
        o.local_quota,
        start_disk::mounted_sample,
    )?;
    let (facts, stale_quota) = match outcome {
        sources::FactsOutcome::Ready(facts) => (facts, None),
        sources::FactsOutcome::QuotaStale { reason, facts } => (facts, Some(reason)),
    };
    Ok(Observed {
        facts,
        measured,
        windows_error,
        stale_quota,
        windows,
        accounts,
        writer_quota_rows,
        supplied_quota,
    })
}

/// Why this Keeper login may not start, as a readback and a recorded tick ask.
pub(in crate::feeder) fn principal_refusal(
    o: &Options,
    keeper: &dyn Transport,
    end: Option<Instant>,
) -> Result<Option<String>, String> {
    if !o.readback && !o.record_shadow {
        return Ok(None);
    }
    // The login that would claim, which a live computer keeps apart from the reading one.
    let claimant = keeper.claimant().unwrap_or(keeper);
    match claimant.call_before("whoami?fmt=json", None, end) {
        Ok(principal) => {
            let role = principal["role"].as_str().unwrap_or("unknown");
            let name = principal["name"].as_str().unwrap_or("unknown");
            let accepted = match role {
                "l1" | "worker" => true,
                // A recorded dry tick only lists; a computer may log in as its spawner.
                "spawner" => o.dry && o.record_shadow,
                _ => false,
            };
            Ok((!accepted).then(|| format!("keeper_principal:{name}:{role}")))
        }
        Err(error) if error == DEADLINE => Err(error),
        Err(error) => Ok(Some(format!("keeper_principal_unavailable: {error}"))),
    }
}

/// What one judgement reads besides the policy, the ready items and the two bounds.
pub(in crate::feeder) struct Readings<'a> {
    pub(in crate::feeder) observed: &'a Observed,
    pub(in crate::feeder) runs: &'a [Run],
    pub(in crate::feeder) fleet: Option<attempts::Fleet>,
    /// The start record; `None` when it cannot be read.
    pub(in crate::feeder) starts: Option<&'a [Value]>,
    /// The Keeper's start budgets.
    pub(in crate::feeder) budget: Option<&'a Result<Value, String>>,
    pub(in crate::feeder) principal: Option<String>,
    /// Why the strict list of this computer's writers was not read.
    pub(in crate::feeder) writers_unread: Option<sources::Unread>,
    pub(in crate::feeder) now: i64,
    /// This computer only orchestrates: the start goes to the worker the placement ranks first.
    pub(in crate::feeder) controller: bool,
}

/// The facts and limits as judged, what stands against a start and the items that are out.
pub(in crate::feeder) struct Judged {
    pub(in crate::feeder) facts: HostFacts,
    pub(in crate::feeder) reasons: Vec<String>,
    /// A record of this computer or the attempt history cannot be read: the tick is a fault.
    pub(in crate::feeder) lost: bool,
    pub(in crate::feeder) withheld: Vec<Value>,
    pub(in crate::feeder) family_skips: Vec<Value>,
    pub(super) budget_skips: Vec<Value>,
    pub(super) configured_cap: Option<usize>,
    /// The free CPU, memory and disk a start is decided on.
    pub(in crate::feeder) resources: Value,
    pub(super) measurement: Option<Value>,
    pub(super) open_pulls: Option<Value>,
    pub(super) backlog: backlog::Backlog,
    pub(super) best_fresh: Option<f64>,
    pub(super) booked_until: Option<f64>,
    pub(super) booking_error: Option<String>,
    pub(super) native_quota: writer_order::Quota,
    /// Every fresh account is booked, so no quota observation counts.
    pub(super) all_fresh_booked: bool,
    pub(super) placement: Value,
    /// What could not be read, when the writers of this computer are unreadable.
    pub(super) unreadable_source: Option<String>,
}

/// Judge the host and `ready` under `policy`; both are left as judged.
#[allow(clippy::too_many_arguments)]
pub(in crate::feeder) fn judge(
    o: &Options,
    home: &Path,
    env: &Env,
    state: &Path,
    policy: &mut Policy,
    readings: Readings<'_>,
    ready: &mut Value,
    open_pulls: impl FnOnce() -> Result<usize, String>,
    landing_backlog: impl FnOnce(Option<usize>) -> backlog::Backlog,
) -> Result<Judged, String> {
    let Readings {
        observed,
        runs,
        fleet,
        starts,
        budget,
        principal,
        writers_unread,
        now,
        controller,
    } = readings;
    let mut facts = observed.facts.clone();
    // A controller judges the worker the placement ranks first, by that worker's readings; its
    // own memory, drive and load say nothing about where the writer will run. It reads the
    // placement first for that; a worker reads it last, after the Keeper and backlog reads.
    let early = controller.then(|| placement_record::read_current(home, env, Some(runs), policy));
    let remote = early
        .as_ref()
        .and_then(|placement| placement["winner"].as_str())
        .map(str::to_owned);
    if let (Some(winner), Some(placement)) = (&remote, &early) {
        let row = &placement["candidates"][winner.as_str()];
        facts.host.clone_from(winner);
        facts.free_ram_bytes = row["free_memory_mb"].as_u64().unwrap_or(0) << 20;
        facts.free_disk_bytes = row["build_free_bytes"].as_u64().unwrap_or(0);
        facts.running_writers = row["running_writers"].as_u64().unwrap_or(0) as usize;
        facts.cpu_pressure_avg300 = None;
    }
    let measured = observed.measured.filter(|_| !controller);
    let accounts = &observed.accounts;
    // The cap is chosen by the name the facts came with, then held under the computer's one name.
    let name = canonical_host(&facts.host, policy);
    if let Some(cap) = writer_limit(&facts.host, policy) {
        policy.max_writers.insert(name.clone(), cap);
    }
    facts.host = name;
    let bookings = quota::booked::active_limits(home, env, now, policy.quota_max_age_seconds);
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
    let native_quota = if booked_until.is_some() || all_fresh_booked {
        writer_order::Quota::Ceiling
    } else {
        let reading = writer_order::headroom(accounts.iter().filter_map(|(name, account)| {
            (!bookings
                .as_ref()
                .is_ok_and(|limits| limits.accounts.contains_key(name)))
            .then_some(account)
        }));
        if bookings.is_err() {
            writer_order::Quota::Unknown
        } else if matches!(reading, writer_order::Quota::Fresh(_)) {
            reading
        } else if let Some(percent) = observed
            .supplied_quota
            .filter(|q| (0.0..=100.0).contains(q))
        {
            writer_order::Quota::Fresh(percent)
        } else if observed
            .stale_quota
            .as_deref()
            .is_some_and(|why| why.contains("outside its freshness window"))
        {
            writer_order::Quota::Stale
        } else {
            reading
        }
    };
    facts.quota_remaining_percent = if all_fresh_booked {
        None
    } else {
        best_fresh.or(facts.quota_remaining_percent)
    };
    if let Some(fleet) = fleet {
        facts.fleet = fleet;
    }
    // A start counts its estimate until its attempt ends and reports what it used.
    if let Some(rows) = starts {
        let booked = start_record::outstanding_tokens(rows, now, &facts.fleet.reported_runs);
        facts.fleet.tokens_last_hour = facts.fleet.tokens_last_hour.saturating_add(booked);
    }
    let family_skips = attempts::skip_barren(ready, &facts.fleet);
    let budget_skips = match budget {
        Some(Ok(view)) => backoff::filter(ready, view),
        _ => Vec::new(),
    };
    let mut withheld = selection::drop_never_taken(ready);
    if let Some(setting) = &o.setting {
        withheld.extend(setting.keep_listed(ready));
    }
    let open_pulls = policy.open_pr_bound.map(|bound| {
        let (skipped, report) = selection::bound_open_pulls(ready, bound, open_pulls());
        withheld.extend(skipped);
        report
    });
    let configured_cap = writer_limit(&facts.host, policy);
    if let Some(setting) = &o.setting {
        setting.cap_writers(policy, &facts.host, runs);
    }
    let resources = live::resources(&facts, measured.map(|measured| measured.cpu));
    let measurement = if let Some(measured) = measured {
        let free_ram_bytes = facts.free_ram_bytes;
        let limits = capacity::live_limits(&o.repo, &facts.host, policy, runs)?;
        let budget = capacity::apply(&mut facts, policy, measured.cpu, limits)?;
        Some(capacity_line(
            &facts,
            free_ram_bytes,
            policy,
            measured,
            &budget,
            limits,
        ))
    } else {
        None
    };
    let mut reasons = refusals(&facts, policy, None);
    // A computer without a recent success runs one writer, a parked one counted too.
    let parked = runs
        .iter()
        .any(|run| run.writer() && same_host(&run.host, &facts.host, policy));
    let canary = "canary_in_progress";
    if facts.fleet.known
        && facts.fleet.error.is_none()
        && facts.fleet.host_ok_24h == 0
        && parked
        && !reasons.iter().any(|reason| reason == canary)
    {
        reasons.push(canary.into());
    }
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
    reasons.extend(principal);
    // A host pause counted on a part of the history pauses too late.
    if let (Some(_), Some(why)) = (&o.setting, &facts.fleet.history_unknown) {
        reasons.push(format!("attempt_history_unknown: {why}"));
    }
    if let Some(Err(error)) = budget {
        reasons.push(format!("feeder_backoff_unavailable: {error}"));
    }
    let budgeted = policy.token_budget_per_hour.is_some();
    let record = live::unreadable(env, home, state, o.setting.is_some(), budgeted);
    let lost = record
        .map(|(reason, source)| sources::Unread {
            reason,
            fault: true,
            source,
        })
        .or(writers_unread);
    if let Some(unread) = &lost {
        reasons.insert(0, unread.reason.into());
    }
    // A dry decision states the hourly start limit a real one would meet.
    let limit = o.setting.as_ref().zip(starts);
    reasons.extend(limit.and_then(|(setting, rows)| setting.used_up(rows, now)));
    let unread_history = reasons.iter().any(|reason| {
        [
            "attempts_unavailable",
            "token_total_unknown",
            "attempt_history_unknown",
        ]
        .iter()
        .any(|unread| reason.starts_with(unread))
    });
    check_source()?;
    let backlog = landing_backlog(policy.landing_backlog_max);
    if let Some(reason) = &backlog.refusal {
        reasons.push(reason.clone());
    }
    let placement =
        early.unwrap_or_else(|| placement_record::read_current(home, env, Some(runs), policy));
    match placement["winner"].as_str() {
        Some(winner) if !same_host(winner, &facts.host, policy) => {
            reasons.push("another_host_ranked_first".into());
        }
        None if placement["evaluated"] == true => reasons.push("shared_placement_refused".into()),
        None if controller => reasons.push("no_worker_reading".into()),
        _ => (),
    }
    // The launch below starts the run on the computer that ticks and checks only its drives.
    if controller && !o.dry {
        reasons.push("remote_start_not_wired".into());
    }
    Ok(Judged {
        facts,
        reasons,
        // A history or a token total that was not read is a fault too, not an ordinary hold.
        lost: lost.as_ref().is_some_and(|unread| unread.fault) || unread_history,
        withheld,
        family_skips,
        budget_skips,
        configured_cap,
        resources,
        measurement,
        open_pulls,
        backlog,
        best_fresh,
        booked_until,
        booking_error: bookings.err(),
        native_quota,
        all_fresh_booked,
        placement,
        unreadable_source: lost.and_then(|unread| unread.source),
    })
}
