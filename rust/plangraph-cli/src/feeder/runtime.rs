//! Thin I/O adapter. No selection logic belongs here; these calls can become activities.
#[cfg(test)]
use super::adapters::Keeper;
use super::adapters::{claim_env, Adapters, Env, Logins, Transport};
use super::deadline::{check_source, source_deadline, work_deadline, Deadlines, DEADLINE};
use super::notices::NoticeKind;
use super::{backoff, capacity, sources, *};
use pg_worker_core::host_launch::feeder_off;
use std::fs;

mod capacity_line;
use capacity_line::capacity_line;
mod command;
pub(super) mod judge;
#[cfg(test)]
pub(super) use command::options;
pub use command::{run, run_mechanical_tick};
mod placement_record;
mod reads;
use reads::{decision, decision_for_pick};
mod pick_command;
pub(super) mod state;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub(super) struct Options {
    pub(super) dry: bool,
    pub(super) readback: bool,
    pub(super) record_shadow: bool,
    trial_pick: bool,
    start_pick: Option<String>,
    started: Option<Instant>,
    live: bool,
    pub(super) policy: PathBuf,
    /// `--policy` named it; such a policy never makes this computer live.
    policy_by_hand: bool,
    facts: PathBuf,
    rules: PathBuf,
    pub(super) repo: PathBuf,
    /// Where `--live-facts` reads the kernel counters; tests point it at a fixture.
    pub(super) proc: PathBuf,
    /// Opens `<proc>/pressure/cpu`; tests inject an error here.
    pub(super) open_psi: capacity::OpenPsi,
    pub(super) clock: fn() -> i64,
    pub(super) disk_usage: fn(&Path) -> std::io::Result<u64>,
    local_quota: sources::LocalQuota,
    writer_route: writer_order::Route,
    pub(super) landing_backlog: fn(&Path, &Env, Option<usize>) -> backlog::Backlog,
    pub(super) open_pulls: backlog::OpenPulls,
    /// This computer's setting when it permits real starts; its limits bind every tick.
    pub(super) setting: Option<live::Setting>,
    /// When the tick took its first reading; no spawner starts long after it.
    pub(super) read_at: Instant,
}
/// Load the configured feeder policy for both launches and manual proposals.
pub(super) fn load_policy(path: &Path) -> Result<Policy, String> {
    Policy::parse(&fs::read_to_string(path).map_err(|_| "policy unreadable")?)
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
    writers_unread: Option<sources::Unread>,
    keeper: Option<&dyn Transport>,
    trial_inventory: Option<&selection::Prerequisites<'_>>,
) -> Result<Value, String> {
    let now = (o.clock)();
    let mut observed = judge::observe(o, home, env, state, &policy, local, running, now, off)?;
    let kill_switch_ignored = o.dry && observed.facts.kill_switch;
    if o.dry {
        observed.facts.kill_switch = false;
    }
    let host = canonical_host(&observed.facts.host, &policy);
    let fleet = match keeper {
        Some(keeper) => {
            // A start needs the whole history, for the host pause as for a token budget.
            let complete = policy.token_budget_per_hour.is_some()
                || o.setting.is_some()
                || o.start_pick.is_some();
            let history = attempts::fetch(keeper, None, complete)?;
            check_source()?;
            // Judged at the clock of this read, so an attempt that ended during the earlier
            // reads is inside the window.
            Some(history.judged(&host, &policy, (o.clock)()))
        }
        None => None,
    };
    // Every ready item reports its budget, a family-paused one included.
    let keys: Vec<String> = ready["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["key"].as_str().map(str::to_owned))
        .collect();
    // Dry and live ticks judge the start budget from the same Keeper projection.
    let budget = match keeper.map(backoff::inspect) {
        Some(Err(error)) if error == DEADLINE => return Err(error),
        budget => budget,
    };
    check_source()?;
    let principal = match keeper {
        Some(keeper) => judge::principal_refusal(o, keeper, work_deadline())?,
        None => None,
    };
    let starts = start_record::records(state);
    let mut filtered = ready.clone();
    let judged = judge::judge(
        o,
        home,
        env,
        state,
        &mut policy,
        judge::Readings {
            observed: &observed,
            runs: running,
            fleet,
            starts: starts.as_deref(),
            budget: budget.as_ref(),
            principal,
            writers_unread,
            now,
        },
        &mut filtered,
        || (o.open_pulls)(&o.repo, env),
        |max| (o.landing_backlog)(&o.repo, env, max),
    )?;
    let judge::Judged {
        facts,
        mut reasons,
        lost,
        withheld,
        family_skips,
        budget_skips,
        configured_cap,
        mut resources,
        measurement,
        open_pulls,
        backlog,
        best_fresh,
        booked_until,
        booking_error,
        native_quota,
        all_fresh_booked,
        placement,
        unreadable_source,
    } = judged;
    let ready = &filtered;
    let candidate = pick_batch(ready, running, &policy);
    let eligible = !candidate.is_empty();
    // A tick with a live setting proposes what that setting permits it to start.
    policy.one_start = o.setting.is_some();
    policy.pick_input = o.start_pick.is_some();
    policy.dry_starts = o
        .setting
        .as_ref()
        .zip(starts.as_ref())
        .filter(|_| o.dry)
        .map(|(setting, rows)| setting.room(rows, now));
    let route = |candidate: &[Task]| {
        (!policy.writer_models.is_empty() && !candidate.is_empty()).then(|| {
            writer_order::select(
                &policy.writer_models,
                |budget| {
                    if budget.model == writer_order::native_model() {
                        native_quota
                    } else {
                        let accounts = observed.writer_quota_rows.as_ref().map_or_else(
                            BTreeMap::new,
                            |rows| {
                                quota::account_quota(
                                    rows,
                                    &budget.quota_provider,
                                    now,
                                    policy.quota_max_age_seconds,
                                )
                            },
                        );
                        writer_order::headroom(accounts.values())
                    }
                },
                |family| (o.writer_route)(env, &o.repo, candidate, policy.estimate_tokens, family),
            )
        })
    };
    let selection = route(&candidate);
    let reviews = home.join(".local/share/plangraph/handoffs/plan-order/reviews");
    let claiming = claim_env(env);
    let mut trial_reasons = reasons.clone();
    if off {
        trial_reasons.insert(0, "kill_switch".into());
    }
    apply_writer_route(&mut reasons, selection.as_ref());
    if let Some(selected) = &selection {
        resources["writer_selection"] = selected.report();
    }
    let writer_report = selection.as_ref().map(writer_order::Selection::report);
    let mut notices = BTreeMap::new();
    if let Some(error) = &observed.windows_error {
        notices.insert(
            NoticeKind::WindowsRamLiveProbe,
            format!("windows_ram_live_probe: {error}"),
        );
    }
    let incomplete_quota = observed.accounts.values().any(|account| account.incomplete);
    if incomplete_quota
        || (!all_fresh_booked
            && facts
                .quota_remaining_percent
                .is_none_or(|q| !(0.0..=100.0).contains(&q)))
    {
        notices.insert(
            NoticeKind::QuotaStale,
            observed.stale_quota.clone().unwrap_or_else(|| {
                if incomplete_quota {
                    "quota_stale: incomplete Codex account observations".into()
                } else {
                    "quota_stale: no usable Codex observation".into()
                }
            }),
        );
    }
    if let Some(error) = booking_error {
        notices.insert(
            NoticeKind::QuotaBookingUnreadable,
            format!("quota_booking_unreadable: {error}"),
        );
    }
    let windows = &observed.windows;
    let decorate = |mut row: Value| -> Result<Value, String> {
        if let Some(report) = &writer_report {
            row["writer_selection"] = report.clone();
            if row["first_refused"].is_object() {
                row["first_refused"]["leg"] = report["leg"].clone();
            }
            for field in ["started", "would_start"] {
                if let Some(starts) = row[field].as_array_mut() {
                    for start in starts {
                        start["writer_selection"] = report.clone();
                    }
                }
            }
        }
        placement_record::attach(&mut row, &placement);
        if kill_switch_ignored {
            row["kill_switch_ignored"] = json!(true);
        }
        if let Some(measurement) = measurement {
            row["capacity"] = measurement;
        }
        // Every tick row names its host so the decision log line stands alone.
        row["host"] = json!(facts.host);
        if let Some(source) = &unreadable_source {
            row["unreadable_source"] = json!(source);
        }
        row["notices"] = json!(notices.values().collect::<Vec<_>>());
        row["notice_kinds"] = json!(notices.keys().collect::<Vec<_>>());
        row["limits"] = json!({
            "configured_writer_cap": configured_cap,
            "batch_max_items": policy.batch_max_items,
            "live_host": policy.live_host,
            "provider_quota_remaining_percent": facts.quota_remaining_percent,
            "provider_quota_floor_percent": policy.quota_floor_percent,
            "provider_quota_best_fresh_account_percent": best_fresh,
            "provider_limit_until": booked_until,
            "landing_backlog": backlog,
            "token_budget_per_hour": policy.token_budget_per_hour,
            "tokens_last_hour": facts.fleet.tokens_last_hour,
        });
        if let Some(report) = &open_pulls {
            row["limits"]["open_pull_requests"] = report.clone();
        }
        if let Some(Ok(view)) = &budget {
            row["backoff"] = backoff::report(&keys, view, &row);
        }
        if !family_skips.is_empty() || !budget_skips.is_empty() || !withheld.is_empty() {
            let mut skipped = row["skipped"].as_array().cloned().unwrap_or_default();
            skipped.extend(withheld);
            skipped.extend(family_skips);
            skipped.extend(budget_skips);
            row["skipped"] = json!(skipped);
        }
        if o.live && !o.dry && !off {
            let ready = || {
                let implementations = ready["items"].as_array().map_or(0, Vec::len);
                implementations
                    + backoff::discovery::ready_reviews(keeper, running, source_deadline())
            };
            let started = row["slots"].as_u64().unwrap_or(0);
            match super::pool::record_pace(state, windows, running, ready, started, now) {
                Ok(Some(sample)) => row["codex_pool"] = sample,
                Ok(None) => {}
                Err(error) => row["codex_pool_sample_error"] = json!(error.kind().to_string()),
            }
        }
        if let Some(snapshot) = trial_inventory {
            let mut dry = Adapters {
                keeper: super::adapters::Keeper { env: &claiming },
                env: &claiming,
                repo: o.repo.clone(),
                state: state.into(),
                host: facts.host.clone(),
                gate: None,
            };
            reads::trial_pass(
                &mut row,
                snapshot,
                ready,
                running,
                &facts,
                &policy,
                &o.rules,
                &reviews,
                &mut dry,
                &places::spawner_state(env, home),
                now,
                route,
                &trial_reasons,
            );
        }
        Ok(row)
    };
    if !eligible || !reasons.is_empty() {
        let reason = reasons.first().map_or("no_eligible_item", String::as_str);
        let mut row = json!({
            "decision":if eligible {"refused"} else {"idle"},"reason":reason,"refusals":reasons
        });
        if lost {
            row["error"] = json!(true);
        }
        if o.dry && eligible {
            row["first_refused"] = dry_decision::refused(&candidate, &facts.host, reason);
        }
        return decorate(row);
    }
    let rules = fs::read_to_string(&o.rules).map_err(|_| "house rules unreadable")?;
    let unreadable = std::rc::Rc::default();
    let gate = o
        .setting
        .clone()
        .filter(|_| !o.dry)
        .map(|setting| live::Gate {
            home: home.into(),
            state: state.into(),
            options: o.clone(),
            setting,
            computer: facts.host.clone(),
            names: policy.clone(),
            estimate_tokens: policy.estimate_tokens,
            resources,
            env: env.clone(),
            stopped: Default::default(),
            unreadable: std::rc::Rc::clone(&unreadable),
        });
    let writer = selection
        .as_ref()
        .and_then(|selection| selection.writer.as_ref());
    let mut launch_facts = facts.clone();
    if writer.is_some() {
        launch_facts.quota_remaining_percent = None;
    }
    let mut adapter = Adapters {
        keeper: Logins::new(env, &claiming),
        env,
        repo: o.repo.clone(),
        state: state.into(),
        host: facts.host.clone(),
        gate,
    };
    let row = workflow::tick_with_writer(
        ready,
        running,
        &launch_facts,
        &policy,
        &rules,
        &o.repo.to_string_lossy(),
        &reviews.to_string_lossy(),
        o.dry,
        &mut adapter,
        writer,
    );
    let mut row = decorate(row)?;
    if let Some(source) = unreadable.take() {
        row["unreadable_source"] = json!(source);
    }
    Ok(row)
}

/// Apply the selected writer's quota verdict to this proposal's own route.
fn apply_writer_route(reasons: &mut Vec<String>, selection: Option<&writer_order::Selection>) {
    if let Some(selection) = selection {
        if selection.writer.is_some() {
            reasons.retain(|reason| reason != "provider_quota");
        } else if !reasons.iter().any(|reason| reason == "provider_quota") {
            reasons.push("provider_quota".into());
        }
    }
}

#[cfg(all(test, unix))]
mod deadline_tests;
#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod tests;
