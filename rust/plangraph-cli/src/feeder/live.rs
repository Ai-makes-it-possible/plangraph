//! Real starts on one computer: which one, its setting, its start record and the hold read before
//! each start. The repository policy names that computer in `live_host`; its setting is
//! `~/.config/plangraph/feeder-live.toml`, and a missing or unusable one is off.
//! The kill switch `feeder.off` is read before both and wins over them.

use super::capacity::{self, Cpu};
use super::deadline::{deadlines, source_deadline, Deadlines};
use super::start_record::{append, outstanding_tokens, records, starts_last_hour};
use super::{
    attempts, canonical_host, grant, places, same_host, sources, writer_limit, Env, HostFacts,
    Policy, Run, Task, Transport,
};
use pg_worker_core::host_launch::feeder_off;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const SETTING: &str = ".config/plangraph/feeder-live.toml";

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
    /// The repository policy, read again for its `live_host`.
    pub(super) policy: PathBuf,
    pub(super) state: PathBuf,
    pub(super) setting: Setting,
    pub(super) now: fn() -> i64,
    pub(super) computer: String,
    pub(super) estimate_tokens: u64,
    /// The free CPU, memory and disk read for this tick.
    pub(super) resources: Value,
    pub(super) env: Env,
    /// The checkout whose spawner lists this computer's runs.
    pub(super) repo: PathBuf,
    /// The hold that stopped the last start right before the spawner process.
    pub(super) stopped: RefCell<Option<(String, bool)>>,
}

impl Gate {
    /// The switch, the live host and the setting, as they are now.
    fn switched_off(&self) -> Option<(String, bool)> {
        if feeder_off(&self.home) {
            return Some(("kill_switch".into(), false));
        }
        if let Err(held) = this_computer(&self.policy, &self.home, Some(&self.computer)) {
            return Some((held, false));
        }
        match Setting::read(&self.home) {
            Ok(current) if current == self.setting => None,
            Ok(_) => Some(("setting_changed".into(), false)),
            Err(reason) => Some((reason.into(), false)),
        }
    }

    /// The last gate before the spawner process. It reads every source again and takes no limit,
    /// count or grant the tick judged earlier: the grant row, the attempts, the writers and then
    /// the switch, the setting and the policy. What forbids the start or cannot be read is the
    /// error, with whether it is a fault of this computer.
    fn last_gate(&self, keeper: &dyn Transport) -> Result<(), (String, bool)> {
        let held = |reason: &str| (reason.to_owned(), false);
        let fault = |reason: String| (reason, true);
        let policy = || {
            let here = sources::host_override(&self.env);
            match this_computer(&self.policy, &self.home, here) {
                Ok((computer, policy)) if computer == self.computer => Ok(policy),
                Ok(_) => Err(held("computer_changed")),
                Err(reason) => Err((reason, false)),
            }
        };
        let names = policy()?;
        let setting = Setting::read(&self.home).map_err(held)?;
        let granted = grant::check(
            &self.env,
            &self.home,
            &self.repo,
            setting.decision(),
            &self.computer,
            &names,
        );
        let now = (self.now)();
        let end = source_deadline();
        let fleet = attempts::read(keeper, &self.computer, &names, now, end, true);
        // Counted last and under the spawner's lock, which it needs to admit a native writer.
        let _lock = places::admission_lock(&self.env, &self.home)
            .ok_or_else(|| held("writer_admission_busy"))?;
        let writers = places::writers(&self.env, &self.home, &self.repo, &self.computer, &names);

        // The switches are judged first and read last: the reads above take seconds.
        if feeder_off(&self.home) {
            return Err(held("kill_switch"));
        }
        let setting = Setting::read(&self.home).map_err(held)?;
        if setting != self.setting {
            return Err(held("setting_changed"));
        }
        let policy = policy()?;
        granted.map_err(|reason| (reason, false))?;
        let writers = writers.map_err(|_| fault("writers_unreadable".into()))?;
        let fleet = fleet.map_err(fault)?;
        if let Some(error) = fleet.error {
            return Err(fault(format!("attempts_unavailable: {error}")));
        }
        let ceiling = capacity::live_limits(&self.repo, &self.computer, &policy, &[])
            .map_err(fault)?
            .writer_ceiling;
        let cap = writer_limit(&self.computer, &policy).ok_or_else(|| held("unknown_host"))?;
        let cap = cap.min(ceiling.unwrap_or(cap));
        let present = writers.listed.len();
        let occupying = writers.listed.values().filter(|parked| !**parked).count();
        if present >= setting.writers || occupying >= cap {
            return Err(held("max_writers"));
        }
        // A computer without a recent success runs one writer, however it was started.
        if fleet.host_ok_24h == 0 && present > 0 {
            return Err(held("canary_in_progress"));
        }
        let rows = records(&self.state).ok_or_else(|| fault("start_record_unreadable".into()))?;
        let Some(budget) = policy.token_budget_per_hour else {
            return Ok(());
        };
        if let Some(why) = fleet.total_unknown {
            return Err(fault(format!("token_total_unknown: {why}")));
        }
        // The record already holds the estimate of this start, which does not count against it.
        let used = outstanding_tokens(&rows, now, &fleet.reported_runs)
            .saturating_sub(self.estimate_tokens)
            .saturating_add(fleet.tokens_last_hour);
        if used >= budget {
            return Err((format!("token_budget:{used}/{budget}"), false));
        }
        Ok(())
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
        let used_up = self.setting.used_up(&rows, (self.now)());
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
        row["at"] = json!((self.now)());
        row["event"] = json!("start");
        row["computer"] = json!(self.computer);
        row["items"] = json!(items.iter().map(|item| &item.key).collect::<Vec<_>>());
        row["reason"] = json!(format!("{kind} with priority {priority}"));
        row["decision"] = json!(self.setting.decision);
        row["status_path"] = json!(status);
        row["estimate_tokens"] = json!(self.estimate_tokens);
        append(&self.state, row).map_err(|error| (error, true))
    }

    /// Take back the start with this status file: the spawner never ran for it.
    pub(super) fn record_withdrawn(&self, status: &str) {
        let row = json!({"at":(self.now)(),"event":"withdrawn","status_path":status});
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
        let mut row = json!({"at":(self.now)(),"event":"result","status_path":status});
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
