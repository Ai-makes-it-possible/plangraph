//! Real starts on one computer: which one, its setting, its start record and the hold read before
//! each start. The repository policy names that computer in `live_host`; its setting is
//! `~/.config/plangraph/feeder-live.toml`, and a missing or unusable one is off.
//! The kill switch `feeder.off` is read before both and wins over them.

use super::adapters::{output_within, spawner_listing};
use super::capacity::Cpu;
use super::{canonical_host, lanes, same_host, sources, Env, HostFacts, Policy, Run, Task};
use pg_worker_core::host_launch::feeder_off;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SETTING: &str = ".config/plangraph/feeder-live.toml";
const RECORD: &str = "starts.jsonl";
const ROW_CAP: usize = 5000;
const HOUR: i64 = 3600;
/// The spawner's records of this host are read once more before each start.
const LISTING_CAP: Duration = Duration::from_secs(20);

/// What a person allows on this computer.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setting {
    live: bool,
    /// The decision row that permits the first real start of this computer.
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

/// Why this computer is not the one that may start writers. `live_host` of the repository policy
/// names exactly one; `name` is this computer's own name, else the host registry's.
pub(super) fn host_hold(policy: &Path, home: &Path, name: Option<&str>) -> Option<String> {
    let mut policy = match super::runtime::load_policy(policy) {
        Ok(policy) => policy,
        Err(error) => return Some(error.replace(' ', "_")),
    };
    let live_host = policy.live_host.take().unwrap_or_default();
    let live_host = live_host.trim();
    if live_host.is_empty() {
        return Some("no_live_host".into());
    }
    let Ok(local) = super::sources::registry_policy(home, &mut policy) else {
        return Some("host_registry_unreadable".into());
    };
    let named = canonical_host(live_host, &policy);
    let here = name
        .or(local.as_deref())
        .map(|name| canonical_host(name, &policy));
    (here != Some(named)).then(|| format!("not_the_live_host:{live_host}"))
}

/// The start record, oldest row first; `None` when it cannot be read as a whole.
pub(crate) fn records(state: &Path) -> Option<Vec<Value>> {
    let text = match std::fs::read_to_string(state.join(RECORD)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    text.lines()
        .map(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .filter(|row| row["at"].is_i64() && row["event"].is_string())
        })
        .collect()
}

/// The start rows of the hour before `now`.
fn last_hour(rows: &[Value], now: i64) -> impl Iterator<Item = &Value> {
    rows.iter()
        .filter(|row| row["event"] == "start")
        .filter(move |row| {
            row["at"]
                .as_i64()
                .is_some_and(|at| now.saturating_sub(at) < HOUR)
        })
}

/// Starts written down in the hour before `now`.
pub(super) fn starts_last_hour(rows: &[Value], now: i64) -> usize {
    last_hour(rows, now).count()
}

/// The estimated tokens of the last hour's starts whose run has not reported its own.
pub(super) fn outstanding_tokens(rows: &[Value], now: i64, reported: &BTreeSet<String>) -> u64 {
    let has_reported = |start: &Value| {
        rows.iter()
            .filter(|row| row["event"] == "result" && row["status_path"] == start["status_path"])
            .filter_map(|row| row["run_id"].as_str())
            .any(|run| reported.contains(run))
    };
    last_hour(rows, now)
        .filter(|start| !has_reported(start))
        .filter_map(|row| row["estimate_tokens"].as_u64())
        .fold(0, u64::saturating_add)
}

/// Add one row. The caller holds the feeder's tick lock.
fn append(state: &Path, row: Value) -> Result<(), String> {
    let mut rows = records(state).ok_or("start_record_unreadable")?;
    rows.push(row);
    rows.drain(..rows.len().saturating_sub(ROW_CAP));
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    crate::atomic::write(&state.join(RECORD), text.as_bytes())
        .map_err(|_| "start_record_unwritable".into())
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
    /// Host aliases, to match the writer sessions of this computer.
    pub(super) names: Policy,
    /// Run ids of the writers holding a place: the tick's inventory and its own starts.
    pub(super) listed: RefCell<BTreeSet<String>>,
    /// Writers of this computer in that inventory, parked ones included, and those started since.
    pub(super) writers: Cell<usize>,
    /// The hold that stopped the last start right before the spawner process.
    pub(super) stopped: RefCell<Option<(String, bool)>>,
}

impl Gate {
    /// Writers of this computer that were started after the tick's inventory: its launcher
    /// sessions, then the spawner's records, which hold a launch before its session is published.
    fn new_writers(&self) -> Result<usize, String> {
        let listed = self.listed.borrow();
        let here = |host: &str| same_host(host, &self.computer, &self.names);
        let roster = || lanes::claude_roster(&self.env).ok().flatten();
        let mut new: BTreeSet<String> = lanes::live_lane_runs(&lanes::Evidence {
            sessions: &lanes::sessions_dir(&self.home, &self.env),
            jobs: &lanes::jobs_dir(&self.home, &self.env),
            now: std::time::SystemTime::now(),
            listed: &listed,
            roster: &roster,
            pid_alive: &lanes::pid_alive,
            state_fresh: lanes::STATE_FRESH,
        })
        .iter()
        .filter(|row| row["host"].as_str().is_some_and(here))
        .filter_map(|row| row["run_id"].as_str().map(str::to_owned))
        .collect();
        let mut listing = spawner_listing(&self.env, &self.repo);
        listing.arg("--local");
        let runs = sources::read_runs(&output_within(listing, LISTING_CAP)?)?;
        // The spawner's row decides for a run it lists: an ended one's open session holds no place.
        new.retain(|id| runs.iter().all(|run| run.run_id != *id));
        new.extend(
            runs.into_iter()
                .filter(|run| run.writer() && !listed.contains(&run.run_id))
                .filter(|run| run.host.is_empty() || here(&run.host))
                .map(|run| run.run_id),
        );
        Ok(new.len())
    }

    /// The switch, the live host and the setting, as they are now.
    fn switched_off(&self) -> Option<(String, bool)> {
        if feeder_off(&self.home) {
            return Some(("kill_switch".into(), false));
        }
        if let Some(held) = host_hold(&self.policy, &self.home, Some(&self.computer)) {
            return Some((held, false));
        }
        match Setting::read(&self.home) {
            Ok(current) if current == self.setting => None,
            Ok(_) => Some(("setting_changed".into(), false)),
            Err(reason) => Some((reason.into(), false)),
        }
    }

    /// Why a claimed start may no longer happen, read right before the spawner process runs: a
    /// hold, or a writer place that was taken since the tick began. The cause stays in `stopped`.
    pub(super) fn stop_before_spawn(&self) -> Option<String> {
        let new = self.new_writers();
        // The switches are read last: the listings above can take seconds.
        let cause = self.switched_off().or_else(|| match new {
            Ok(new) => (self.writers.get().saturating_add(new) >= self.setting.writers)
                .then(|| ("max_writers".into(), false)),
            Err(_) => Some(("writers_unreadable".into(), true)),
        });
        let reason = cause.as_ref().map(|(reason, _)| reason.clone());
        self.stopped.replace(cause);
        reason
    }

    /// Why no further writer may start now, and whether that is a fault of this computer.
    pub(super) fn hold(&self) -> Option<(String, bool)> {
        if let Some(held) = self.switched_off() {
            return Some(held);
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
                self.writers.set(self.writers.get().saturating_add(1));
                let id = run["run_id"].as_str().map(str::to_owned);
                self.listed.borrow_mut().extend(id);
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
