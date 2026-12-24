//! Real starts on one computer: which one, its setting, its start record and the hold read before
//! each start. The repository policy names that computer in `live_host`; its setting is
//! `~/.config/plangraph/feeder-live.toml`, and a missing or unusable one is off.
//! The kill switch `feeder.off` is read before both and wins over them.

use super::capacity::Cpu;
use super::deadline::{deadlines, Deadlines};
use super::runtime::{decision, hold_unpermitted, Options, OwnStart};
use super::start_record::{append, records, starts_last_hour};
use super::{canonical_host, places, same_host, sources, Env, HostFacts, Policy, Run, Task};
use pg_worker_core::host_launch::feeder_off;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SETTING: &str = ".config/plangraph/feeder-live.toml";
/// How long after its first read the second decision may still start a writer.
const DECISION_LIFE: Duration = Duration::from_secs(60);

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
    /// The policy the tick decided under.
    pub(super) limits: Policy,
    pub(super) estimate_tokens: u64,
    /// The free CPU, memory and disk read for this tick.
    pub(super) resources: Value,
    pub(super) env: Env,
    /// Items this tick tried and could not take.
    pub(super) passed_over: RefCell<BTreeSet<String>>,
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
        let name = sources::host_override(&self.env);
        match this_computer(&self.options.policy, &self.home, name) {
            Ok((computer, policy)) if computer == self.computer => Ok(policy),
            Ok(_) => Err(held("computer_changed")),
            Err(reason) => Err(held(reason)),
        }
    }

    /// The last gate before the spawner process: the tick's own decision, computed again under
    /// the spawner's admission lock. Returns the instant after which nothing starts, one minute
    /// after the second decision's first read.
    fn last_gate(
        &self,
        claims: &BTreeMap<String, u64>,
        status: &str,
    ) -> Result<Instant, (String, bool)> {
        let life = (self.options.monotonic)() + DECISION_LIFE;
        let end = deadlines().map_or(life, |d| d.launch.min(life));
        // Every read ends here, so the claims can still be given back.
        let _bounded = Deadlines {
            work: end,
            launch: end,
            hard: end,
        }
        .install();
        let _lock = places::admission_lock(&self.env, &self.home)
            .ok_or_else(|| held("writer_admission_busy"))?;
        let chosen = self.choose_again(claims, status);
        if Instant::now() >= life {
            return Err(held("facts_too_old"));
        }
        chosen.map(|()| life)
    }

    /// Run the tick's decision again, read-only, then its permission reads and switches, which
    /// come last. Only a start of the same batch on this computer under the same limits passes.
    fn choose_again(
        &self,
        claims: &BTreeMap<String, u64>,
        status: &str,
    ) -> Result<(), (String, bool)> {
        let setting = Setting::read(&self.home).map_err(held)?;
        if setting != self.setting {
            return Err(held("setting_changed"));
        }
        let mut options = self.options.clone();
        options.started = None;
        options.dry = true;
        options.setting = Some(setting);
        options.own = Some(OwnStart {
            claims: claims.clone(),
            status: status.into(),
            passed_over: self.passed_over.borrow().clone(),
        });
        let row = decision(&self.home, &self.env, &options, &self.state).map_err(fault)?;

        let mut permit = self.options.clone();
        permit.dry = false;
        if let Some(reason) = hold_unpermitted(&self.home, &self.env, &mut permit) {
            return Err(held(reason));
        }
        if let Some(held) = self.switched_off() {
            return Err(held);
        }
        same_start(&row, claims, &self.computer)?;
        let mut limits = super::runtime::load_policy(&self.options.policy).map_err(fault)?;
        sources::registry_policy(&self.home, &mut limits).map_err(fault)?;
        if limits != self.limits {
            return Err(held("limits_changed"));
        }
        Ok(())
    }

    /// Why a claimed start may no longer happen, decided right before the spawner process runs,
    /// else the instant after which it may not run. The cause stays in `stopped`.
    pub(super) fn stop_before_spawn(
        &self,
        claims: &BTreeMap<String, u64>,
        status: &str,
    ) -> Result<Instant, String> {
        self.last_gate(claims, status).map_err(|cause| {
            let reason = cause.0.clone();
            self.stopped.replace(Some(cause));
            reason
        })
    }

    /// The second decision outlived its bound before the spawner process could run.
    pub(super) fn expired(&self) {
        self.stopped.replace(Some(held("facts_too_old")));
    }

    /// The tick tried `key` and could not take it.
    pub(super) fn pass_over(&self, key: &str) {
        self.passed_over.borrow_mut().insert(key.into());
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

/// Whether the second decision starts exactly the claimed batch on this computer; else why not.
fn same_start(
    row: &Value,
    claims: &BTreeMap<String, u64>,
    computer: &str,
) -> Result<(), (String, bool)> {
    let claimed: BTreeSet<&str> = claims.keys().map(String::as_str).collect();
    let chosen: BTreeSet<&str> = row["would_start"][0]["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let starts = row["decision"] == "would_spawn";
    if starts && chosen == claimed && row["host"] == computer {
        return Ok(());
    }
    // What the decision says against one of the claimed items.
    let member = ["skipped", "parked"]
        .iter()
        .filter_map(|list| row[*list].as_array())
        .flatten()
        .find(|skip| {
            skip["item_key"]
                .as_str()
                .is_some_and(|key| claimed.contains(key))
        })
        .and_then(|skip| skip["reason"].as_str());
    let general = row["reason"]
        .as_str()
        .filter(|reason| !starts && *reason != "no_eligible_item");
    // A full computer is named before the canary it also is.
    let full = row["refusals"]
        .as_array()
        .is_some_and(|reasons| reasons.iter().any(|reason| reason == "max_writers"));
    let general = match general {
        Some("canary_in_progress") if full => Some("max_writers"),
        other => other,
    };
    let reason = general.or(member).unwrap_or("batch_changed");
    Err((reason.into(), row["error"] == true))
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
