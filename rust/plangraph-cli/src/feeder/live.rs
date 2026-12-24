//! Real starts on one computer: which one, its setting, its start record and the hold read before
//! each start. The repository policy names that computer in `live_host`; its setting is
//! `~/.config/plangraph/feeder-live.toml`, and a missing or unusable one is off.
//! The kill switch `feeder.off` is read before both and wins over them.

use super::capacity::Cpu;
use super::deadline::{deadlines, source_deadline, Deadlines};
use super::runtime::{judge, Options};
use super::start_record::{append, records, starts_last_hour};
use super::{
    attempts, backlog, canonical_host, grant, places, same_host, sources, start_disk,
    with_spec_write_sets, Env, HostFacts, NoStart, Policy, Run, Task, Transport,
};
use pg_worker_core::host_launch::feeder_off;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const SETTING: &str = ".config/plangraph/feeder-live.toml";
/// The oldest first read the last gate still decides on.
const SNAPSHOT_SECONDS: i64 = 60;

/// What a person allows on this computer.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setting {
    live: bool,
    /// The decision whose row permits real starts of this computer.
    decision: Option<String>,
    starts_per_hour: usize,
    /// Writers at the same time, parked ones included.
    writers: usize,
    projects: Vec<String>,
}

impl Setting {
    /// The setting that permits real starts, or why this computer is off.
    pub(super) fn read(home: &Path) -> Result<Self, &'static str> {
        let text =
            std::fs::read_to_string(home.join(SETTING)).map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => "no_setting",
                _ => "setting_unreadable",
            })?;
        let setting: Self = toml::from_str(&text).map_err(|_| "setting_invalid")?;
        if !setting.live {
            return Err("setting_off");
        }
        let named = setting
            .decision
            .as_deref()
            .and_then(|id| id.strip_prefix("D-"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if !named {
            return Err("no_decision");
        }
        Ok(setting)
    }

    /// The id of the decision this setting names.
    pub(super) fn decision(&self) -> &str {
        self.decision.as_deref().unwrap_or_default()
    }

    /// The starts of the last hour and how many an hour may hold.
    pub(super) fn room(&self, rows: &[Value], now: i64) -> (usize, usize) {
        (starts_last_hour(rows, now), self.starts_per_hour)
    }

    /// Why the starts of the last hour leave no further one.
    pub(super) fn used_up(&self, rows: &[Value], now: i64) -> Option<String> {
        hourly_hold(self.room(rows, now)).map(|(reason, _)| reason)
    }

    /// Lower the writer limit of `host` to what the setting still allows. A parked writer keeps
    /// its place in this count.
    pub(super) fn cap_writers(&self, policy: &mut Policy, host: &str, running: &[Run]) {
        let Some(listed) = super::writer_limit(host, policy) else {
            return;
        };
        let parked = running
            .iter()
            .filter(|run| run.writer() && run.writer_place_released)
            .filter(|run| same_host(&run.host, host, policy))
            .count();
        let cap = listed.min(self.writers.saturating_sub(parked));
        policy.max_writers.insert(host.into(), cap);
    }

    /// Drop the ready items of projects this computer does not take; the rows say which.
    pub(super) fn keep_listed(&self, ready: &mut Value) -> Vec<Value> {
        let mut skipped = Vec::new();
        if let Some(items) = ready["items"].as_array_mut() {
            items.retain(|item| {
                let key = item["key"].as_str().unwrap_or_default();
                let listed = key
                    .split_once(':')
                    .is_some_and(|(project, _)| self.projects.iter().any(|p| p == project));
                if !listed {
                    skipped.push(json!({"item_key":key,"reason":"project_not_listed"}));
                }
                listed
            });
        }
        skipped
    }
}

/// The hold of an hour that already holds `used` of `limit` starts.
pub(super) fn hourly_hold((used, limit): (usize, usize)) -> Option<(String, bool)> {
    (used >= limit).then(|| (format!("starts_per_hour:{used}/{limit}"), false))
}

/// This computer's one name and the policy's host names, when it is the computer that may start
/// writers: `live_host` of the repository policy names exactly one. `name` is this computer's own
/// name, else the host registry's.
pub(super) fn this_computer(
    policy: &Path,
    home: &Path,
    name: Option<&str>,
) -> Result<(String, Policy), String> {
    let mut policy =
        super::runtime::load_policy(policy).map_err(|error| error.replace(' ', "_"))?;
    let live_host = policy.live_host.take().unwrap_or_default();
    let live_host = live_host.trim();
    if live_host.is_empty() {
        return Err("no_live_host".into());
    }
    let Ok(local) = super::sources::registry_policy(home, &mut policy) else {
        return Err("host_registry_unreadable".into());
    };
    let named = canonical_host(live_host, &policy);
    let here = name
        .or(local.as_deref())
        .map(|name| canonical_host(name, &policy));
    if here.as_ref() != Some(&named) {
        return Err(format!("not_the_live_host:{live_host}"));
    }
    Ok((named, policy))
}

/// What of this computer's own records cannot be read; a dry tick reports it as a live one does.
pub(super) fn unreadable(
    env: &Env,
    home: &Path,
    state: &Path,
    with_setting: bool,
    budgeted: bool,
) -> Option<&'static str> {
    if (with_setting || budgeted) && records(state).is_none() {
        Some("start_record_unreadable")
    } else if with_setting && places::records_unreadable(env, home) {
        Some("writers_unreadable")
    } else {
        None
    }
}

/// What every tick of the public command reports: why it may not start, and the limits.
pub(super) fn report(
    setting: Option<&Setting>,
    held_by: Option<&str>,
    state: &Path,
    now: i64,
) -> Value {
    let mut row = setting.map_or_else(|| json!({}), |setting| json!(setting));
    row["held_by"] = json!(held_by);
    row["starts_last_hour"] = json!(records(state).map(|rows| starts_last_hour(&rows, now)));
    row
}

/// The checks and the record around each real start of one tick.
pub(super) struct Gate {
    pub(super) home: PathBuf,
    pub(super) state: PathBuf,
    /// The tick's command: its repository policy, checkout, clock and probes.
    pub(super) options: Options,
    pub(super) setting: Setting,
    pub(super) computer: String,
    pub(super) estimate_tokens: u64,
    /// The free CPU, memory and disk read for this tick.
    pub(super) resources: Value,
    pub(super) env: Env,
    /// The status file and items of the start that is being made.
    pub(super) batch: RefCell<(String, Vec<Task>)>,
    /// The hold that stopped the last start right before the spawner process.
    pub(super) stopped: RefCell<Option<(String, bool)>>,
}

fn held(reason: impl Into<String>) -> (String, bool) {
    (reason.into(), false)
}

fn fault(reason: impl Into<String>) -> (String, bool) {
    (reason.into(), true)
}

impl Gate {
    /// The switch, the live host and the setting, as they are now.
    fn switched_off(&self) -> Option<(String, bool)> {
        if feeder_off(&self.home) {
            return Some(held("kill_switch"));
        }
        if let Err(reason) = self.policy() {
            return Some(reason);
        }
        match Setting::read(&self.home) {
            Ok(current) if current == self.setting => None,
            Ok(_) => Some(held("setting_changed")),
            Err(reason) => Some(held(reason)),
        }
    }

    /// The repository policy of now, while it still names this computer.
    fn policy(&self) -> Result<Policy, (String, bool)> {
        let name = sources::host_override(&self.env).unwrap_or(&self.computer);
        match this_computer(&self.options.policy, &self.home, Some(name)) {
            Ok((computer, policy)) if computer == self.computer => Ok(policy),
            Ok(_) => Err(held("computer_changed")),
            Err(reason) => Err(held(reason)),
        }
    }

    /// The last gate before the spawner process. It judges one snapshot with the tick's own
    /// rules; a snapshot too old says neither that the start may happen nor why not.
    fn last_gate(&self, keeper: &dyn Transport) -> Result<(), (String, bool)> {
        let clock = self.options.clock;
        let first_read = clock();
        let judged = self.judge_snapshot(keeper);
        if clock().saturating_sub(first_read) > SNAPSHOT_SECONDS {
            return Err(held("facts_too_old"));
        }
        judged
    }

    /// Read every source and judge: writers and attempts first, then the other slow sources and
    /// the open pull requests, the grant row as the last remote one and the local files last.
    /// Nothing the tick judged is taken over. What cannot be read is the error, with whether it
    /// is a fault of this computer.
    fn judge_snapshot(&self, keeper: &dyn Transport) -> Result<(), (String, bool)> {
        let (o, env, home) = (&self.options, &self.env, &self.home);
        // These names and bounds say only what to read; the judgement uses the policy read last.
        let names = self.policy()?;
        let _lock =
            places::admission_lock(env, home).ok_or_else(|| held("writer_admission_busy"))?;
        let writers = places::writers(env, home, &o.repo, &self.computer, &names);
        // After the writers, so that an attempt that ended during their count is seen.
        let answer = attempts::fetch(keeper, source_deadline(), true);
        let runs = writers.as_deref().unwrap_or_default();
        let observed = judge::observe(
            o,
            home,
            env,
            &self.state,
            &names,
            Some(&self.computer),
            runs,
            (o.clock)(),
            false,
        );
        let waiting = (o.landing_backlog)(&o.repo, env, names.landing_backlog_max);
        let open = names.open_pr_bound.map(|_| (o.open_pulls)(&o.repo, env));
        let principal = judge::principal_refusal(o, keeper, source_deadline());
        let decision = self.setting.decision();
        let granted = grant::check(env, home, &o.repo, decision, &self.computer, &names);

        if feeder_off(home) {
            return Err(held("kill_switch"));
        }
        if Setting::read(home).map_err(held)? != self.setting {
            return Err(held("setting_changed"));
        }
        let mut policy = self.policy()?;
        granted.map_err(held)?;
        writers.as_ref().map_err(|_| fault("writers_unreadable"))?;
        let now = (o.clock)();
        let answer = answer.map_err(fault)?;
        let fleet = answer.judged(&self.computer, &policy, now);
        if let Some(error) = &fleet.error {
            return Err(fault(format!("attempts_unavailable: {error}")));
        }
        let mut observed = observed.map_err(fault)?;
        observed.facts.now = now;
        let batch = self.batch.borrow();
        let (status, items) = (&batch.0, &batch.1);
        let mut starts = records(&self.state).ok_or_else(|| fault("start_record_unreadable"))?;
        // The record already holds this start, which does not count against itself.
        starts.retain(|row| row["status_path"] != status.as_str());
        let (mut ready, unspecified) = with_spec_write_sets(&json!({ "items": items }), &o.repo);
        let judged = judge::judge(
            o,
            home,
            env,
            &self.state,
            &mut policy,
            judge::Readings {
                observed: &observed,
                runs,
                fleet: Some(fleet),
                starts: Some(&starts),
                budget: None,
                principal: principal.map_err(fault)?,
                now,
            },
            &mut ready,
            || open.unwrap_or_else(|| Err("not read".into())),
            |limit| match limit {
                Some(limit) if waiting.limit != Some(limit) => {
                    backlog::project(limit, waiting.pending.ok_or_else(|| "not read".into()))
                }
                Some(_) => waiting,
                None => Default::default(),
            },
        )
        .map_err(fault)?;
        // A missing or open specification, a paused family, or new work above the bound of open
        // pull requests.
        let mut out = unspecified
            .iter()
            .chain(&judged.family_skips)
            .chain(&judged.withheld);
        if let Some(skip) = out.next() {
            return Err(held(skip["reason"].as_str().unwrap_or("item_withheld")));
        }
        // A full computer is named before the canary it also is.
        let full = judged
            .reasons
            .iter()
            .find(|reason| *reason == "max_writers");
        if let Some(reason) = full.or_else(|| judged.reasons.first()) {
            let broken = judged.lost || reason.starts_with("token_total_unknown");
            return Err((reason.clone(), broken));
        }
        match start_disk::may_start_here(env, &self.computer, runs, &policy) {
            Ok(()) => Ok(()),
            Err(NoStart::Full(reason)) => Err(held(reason)),
            Err(NoStart::Fault(reason)) => Err(fault(reason)),
        }
    }

    /// Why a claimed start may no longer happen, read right before the spawner process runs.
    /// The cause stays in `stopped`.
    pub(super) fn stop_before_spawn(&self, keeper: &dyn Transport) -> Option<String> {
        // Every read ends with the launch window, so the claims can still be given back.
        let _bounded = deadlines().map(|d| {
            Deadlines {
                hard: d.launch,
                ..d
            }
            .install()
        });
        let cause = self.last_gate(keeper).err();
        let reason = cause.as_ref().map(|(reason, _)| reason.clone());
        self.stopped.replace(cause);
        reason
    }

    /// Why no further writer may start now, and whether that is a fault of this computer.
    pub(super) fn hold(&self) -> Option<(String, bool)> {
        if let Some(held) = self.switched_off() {
            return Some(held);
        }
        if places::records_unreadable(&self.env, &self.home) {
            return Some(("writers_unreadable".into(), true));
        }
        let Some(rows) = records(&self.state) else {
            return Some(("start_record_unreadable".into(), true));
        };
        let used_up = self.setting.used_up(&rows, (self.options.clock)());
        used_up.map(|reason| (reason, false))
    }

    /// Write the start down before the spawner is asked; a start that cannot be written does not
    /// happen.
    pub(super) fn record_start(&self, items: &[Task], status: &str) -> Result<(), (String, bool)> {
        if let Some(hold) = self.hold() {
            return Err(hold);
        }
        let priority = items.first().map_or(0, |item| item.priority);
        let kind = if items.first().is_some_and(super::selection::started) {
            "started item with a missing part"
        } else {
            "ready item"
        };
        let mut row = self.resources.clone();
        row["at"] = json!((self.options.clock)());
        row["event"] = json!("start");
        row["computer"] = json!(self.computer);
        row["items"] = json!(items.iter().map(|item| &item.key).collect::<Vec<_>>());
        row["reason"] = json!(format!("{kind} with priority {priority}"));
        row["decision"] = json!(self.setting.decision);
        row["status_path"] = json!(status);
        row["estimate_tokens"] = json!(self.estimate_tokens);
        self.batch.replace((status.to_owned(), items.to_vec()));
        append(&self.state, row).map_err(|error| (error, true))
    }

    /// Take back the start with this status file: the spawner never ran for it.
    pub(super) fn record_withdrawn(&self, status: &str) {
        let row = json!({"at":(self.options.clock)(),"event":"withdrawn","status_path":status});
        if let Err(error) = append(&self.state, row) {
            eprintln!("cannot take back the feeder start: {error}");
            // The start stays counted against the hour: this is a fault, not an ordinary hold.
            if let Some((reason, fault)) = self.stopped.borrow_mut().as_mut() {
                reason.push_str(&format!("; start not taken back: {error}"));
                *fault = true;
            }
        }
    }

    /// Write down what the spawner answered for the start with this status file; returns why the
    /// answer could not be written.
    pub(super) fn record_result(
        &self,
        status: &str,
        answer: Result<&Value, &str>,
    ) -> Option<String> {
        let mut row = json!({"at":(self.options.clock)(),"event":"result","status_path":status});
        match answer {
            Ok(run) => {
                row["run_id"] = run["run_id"].clone();
                row["status"] = run["status"].clone();
            }
            Err(error) => row["error"] = json!(super::backoff::redacted(error)),
        }
        let error = append(&self.state, row).err()?;
        eprintln!("cannot record the feeder start result: {error}");
        Some(error)
    }
}

/// The free CPU, memory and disk a start of this tick is decided on.
pub(super) fn resources(facts: &HostFacts, cpu: Option<Cpu>) -> Value {
    let load1 = cpu.and_then(|cpu| cpu.load1);
    json!({
        "cpus": cpu.map(|cpu| cpu.cpus),
        "load1": load1,
        "free_cpus": cpu.zip(load1).map(|(cpu, load)| (cpu.cpus as f64 - load).max(0.0)),
        "cpu_pressure_avg300": facts.cpu_pressure_avg300,
        "free_memory_bytes": facts.free_ram_bytes,
        "free_disk_bytes": facts.free_disk_bytes,
    })
}
