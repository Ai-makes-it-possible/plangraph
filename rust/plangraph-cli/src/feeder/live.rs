//! Real starts on one computer: which one, its setting, its start record and the hold read before
//! each start. The repository policy names that computer in `live_host`; its setting is
//! `~/.config/plangraph/feeder-live.toml`, and a missing or unusable one is off.
//! The kill switch `feeder.off` is read before both and wins over them.
//!
//! A tick decides once, on one set of readings, and starts what it decided. The spawner starts at
//! most [`AGE_LIMIT`] after the first of those readings. Before launch, the feeder counts
//! active and parked writers again. The final check uses the smaller of the local
//! setting and the current policy cap, with the stop switches read after the inventory.
//! The Keeper reservation, one start per tick and the next tick bound other changes.

use super::capacity::Cpu;
use super::runtime::Options;
use super::start_record::{append, records, starts_last_hour};
use super::{canonical_host, places, same_host, sources, Env, HostFacts, Policy, Run, Task};
use pg_worker_core::host_launch::feeder_off;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const SETTING: &str = ".config/plangraph/feeder-live.toml";
/// How long after the first reading of a tick the spawner may still be started.
const AGE_LIMIT: Duration = Duration::from_secs(60);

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

/// An all-fields specimen for checking the published settings catalogue against the reader.
#[cfg(test)]
pub(crate) fn complete_live_setting() -> String {
    toml::to_string(&Setting {
        live: true,
        decision: Some("D-1".into()),
        starts_per_hour: 4,
        writers: 2,
        projects: vec!["plangraph".into()],
    })
    .unwrap()
}

impl Setting {
    /// Require an explicit local setting with automatic starts disabled.
    pub(super) fn require_trial(home: &Path) -> Result<(), &'static str> {
        match Self::read(home) {
            Err("setting_off") => Ok(()),
            Err(reason) => Err(reason),
            Ok(_) => Err("setting_live"),
        }
    }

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

    /// The live ceiling shared by selection and the final start check.
    fn writer_limit(&self, policy: &Policy, host: &str) -> Option<usize> {
        super::writer_limit(host, policy).map(|listed| listed.min(self.writers))
    }

    /// Lower the active limit for selection, which counts parked writers separately.
    pub(super) fn cap_writers(&self, policy: &mut Policy, host: &str, running: &[Run]) {
        let Some(limit) = self.writer_limit(policy, host) else {
            return;
        };
        let parked = running
            .iter()
            .filter(|run| run.writer() && run.writer_place_released)
            .filter(|run| same_host(&run.host, host, policy))
            .count();
        policy
            .max_writers
            .insert(host.into(), limit.saturating_sub(parked));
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
) -> Option<(&'static str, Option<String>)> {
    if (with_setting || budgeted) && records(state).is_none() {
        Some(("start_record_unreadable", None))
    } else if with_setting {
        places::records_unreadable(env, home).map(|source| ("writers_unreadable", Some(source)))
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
    /// The tick's command: its repository policy, checkout, clock and first reading.
    pub(super) options: Options,
    pub(super) setting: Setting,
    pub(super) computer: String,
    /// The host names of the tick's policy.
    pub(super) names: Policy,
    pub(super) estimate_tokens: u64,
    /// The free CPU, memory and disk read for this tick.
    pub(super) resources: Value,
    pub(super) env: Env,
    /// The hold that stopped the last start right before the spawner process.
    pub(super) stopped: RefCell<Option<(String, bool)>>,
    /// What could not be read when unreadable writers held a start; the tick row names it.
    pub(super) unreadable: Rc<RefCell<Option<String>>>,
}

fn held(reason: impl Into<String>) -> (String, bool) {
    (reason.into(), false)
}

impl Gate {
    /// The current policy when the switch is open and this computer's setting still agrees.
    fn enabled_policy(&self) -> Result<Policy, (String, bool)> {
        if feeder_off(&self.home) {
            return Err(held("kill_switch"));
        }
        let policy = self.policy()?;
        match Setting::read(&self.home) {
            Ok(current) if current == self.setting => Ok(policy),
            Ok(_) => Err(held("setting_changed")),
            Err(reason) => Err(held(reason)),
        }
    }

    /// The repository policy of now, while it still names this computer.
    fn policy(&self) -> Result<Policy, (String, bool)> {
        let name = sources::host_override(&self.env);
        match this_computer(&self.options.policy, &self.home, name) {
            Ok((computer, policy)) if computer == self.computer => Ok(policy),
            Ok(_) => Err(held("computer_changed")),
            Err(reason) => Err(held(reason)),
        }
    }

    /// Read the writers, including parked ones, then enforce the live switches and current cap.
    fn places_taken(&self) -> Option<(String, bool)> {
        let (repo, here) = (&self.options.repo, (self.computer.as_str(), &self.names));
        let writers = sources::strict_writers(&self.env, &self.home, repo, here, false, true);
        // The listing can take seconds, so the switches and policy are read after it.
        let policy = match self.enabled_policy() {
            Ok(policy) => policy,
            Err(reason) => return Some(reason),
        };
        let Some(limit) = self.setting.writer_limit(&policy, &self.computer) else {
            return Some(held(format!("unknown_host:{}", self.computer)));
        };
        match writers {
            Ok(writers) => (writers.len() >= limit).then(|| held("max_writers")),
            Err(unread) => {
                self.unreadable.replace(unread.source);
                Some((unread.reason.into(), unread.fault))
            }
        }
    }

    /// Why a claimed start may no longer happen, read right before the spawner process runs: a
    /// stop switch set meanwhile, a writer place taken meanwhile, or readings older than
    /// [`AGE_LIMIT`]. The cause stays in `stopped`.
    pub(super) fn stop_before_spawn(&self) -> Option<String> {
        let places = self.places_taken();
        let too_old =
            || (self.options.read_at.elapsed() >= AGE_LIMIT).then(|| held("facts_too_old"));
        let cause = places.or_else(too_old);
        let reason = cause.as_ref().map(|(reason, _)| reason.clone());
        self.stopped.replace(cause);
        reason
    }

    /// Why no further writer may start now, and whether that is a fault of this computer.
    pub(super) fn hold(&self) -> Option<(String, bool)> {
        if let Err(held) = self.enabled_policy() {
            return Some(held);
        }
        if let Some(source) = places::records_unreadable(&self.env, &self.home) {
            self.unreadable.replace(Some(source));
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
