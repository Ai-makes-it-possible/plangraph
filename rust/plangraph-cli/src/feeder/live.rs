//! Real starts on one computer: which one, its setting, its start record and the hold read before
//! each start. The repository policy names that computer in `live_host`; its setting is
//! `~/.config/plangraph/feeder-live.toml`, and a missing or unusable one is off.
//! The kill switch `feeder.off` is read before both and wins over them.

use super::capacity::Cpu;
use super::{canonical_host, same_host, HostFacts, Policy, Run, Task};
use pg_worker_core::host_launch::feeder_off;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SETTING: &str = ".config/plangraph/feeder-live.toml";
const RECORD: &str = "starts.jsonl";
const ROW_CAP: usize = 5000;
const HOUR: i64 = 3600;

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

/// Starts written down in the hour before `now`.
pub(super) fn starts_last_hour(rows: &[Value], now: i64) -> usize {
    rows.iter()
        .filter(|row| row["event"] == "start")
        .filter(|row| row["at"].as_i64().is_some_and(|at| now - at < HOUR))
        .count()
}

/// The estimated tokens of the starts written down in the hour before `now`.
pub(super) fn estimated_tokens(rows: &[Value], now: i64) -> u64 {
    rows.iter()
        .filter(|row| row["event"] == "start")
        .filter(|row| row["at"].as_i64().is_some_and(|at| now - at < HOUR))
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
}

impl Gate {
    /// Why no further writer may start now, and whether that is a fault of this computer.
    pub(super) fn hold(&self) -> Option<(String, bool)> {
        if feeder_off(&self.home) {
            return Some(("kill_switch".into(), false));
        }
        if let Some(held) = host_hold(&self.policy, &self.home, Some(&self.computer)) {
            return Some((held, false));
        }
        match Setting::read(&self.home) {
            Ok(current) if current == self.setting => {}
            Ok(_) => return Some(("setting_changed".into(), false)),
            Err(reason) => return Some((reason.into(), false)),
        }
        let Some(rows) = records(&self.state) else {
            return Some(("start_record_unreadable".into(), true));
        };
        let (used, limit) = (
            starts_last_hour(&rows, (self.now)()),
            self.setting.starts_per_hour,
        );
        (used >= limit).then(|| (format!("starts_per_hour:{used}/{limit}"), false))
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

    /// Write down what the spawner answered for the start with this status file.
    pub(super) fn record_result(&self, status: &str, answer: Result<&Value, &str>) {
        let mut row = json!({"at":(self.now)(),"event":"result","status_path":status});
        match answer {
            Ok(run) => {
                row["run_id"] = run["run_id"].clone();
                row["status"] = run["status"].clone();
            }
            Err(error) => row["error"] = json!(super::backoff::redacted(error)),
        }
        if let Err(error) = append(&self.state, row) {
            eprintln!("cannot record the feeder start result: {error}");
        }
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
