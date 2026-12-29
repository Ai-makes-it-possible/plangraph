//! What the running services report. A file's value is never taken for a running one.
use super::{
    compare::{properties, seconds},
    list::{List, Source},
    loaded,
};
use crate::feeder::{same_host, Policy};
use chrono::{DateTime, SecondsFormat, Utc};
use pg_worker_core::settings_receipt::{
    Receipt, CLEANUP_RECEIPT, MODEL, POLICY, PROFILE, REGISTRY, SITE,
};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const ANSWER_LIMIT: Duration = Duration::from_secs(5);

/// A value with the time the service gave it, or why there is none and when it last answered.
pub type Report = Result<(String, String), (String, Option<String>)>;

/// What one systemd unit says of itself; `None` where the service manager did not answer.
type Unit = Option<BTreeMap<String, String>>;

pub struct Services<'a> {
    env: &'a BTreeMap<String, String>,
    /// The computer whose own services are read.
    here: String,
    now: DateTime<Utc>,
    feeder: Option<Value>,
    feeder_stale: i64,
    agents: Option<Value>,
    agents_stale: i64,
    units: RefCell<BTreeMap<String, Unit>>,
    /// The former names and aliases under which a computer is the same one.
    names: Policy,
    loads: Vec<Receipt>,
}

/// A time as the page reads it, to the whole second.
pub fn stamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Whether a setting names a value, using the publisher's empty-variable convention.
pub(super) fn presence(value: Option<&str>) -> &'static str {
    if value.is_some_and(|value| !value.is_empty()) {
        "set"
    } else {
        "not set"
    }
}

/// A report of a service that never answered.
fn silent(reason: &str) -> Report {
    Err((reason.into(), None))
}

/// A plain value, or a list of them, as the files' values are written.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::Null | Value::Object(_) => None,
        Value::String(text) => Some(text.clone()),
        Value::Array(rows) => Some(rows.iter().filter_map(text).collect::<Vec<_>>().join(", ")),
        other => Some(other.to_string()),
    }
}

impl<'a> Services<'a> {
    /// Read the reports once for one document.
    pub fn new(
        env: &'a BTreeMap<String, String>,
        here: String,
        agents: Option<&[u8]>,
        now: DateTime<Utc>,
        list: &List,
        names: Policy,
        mut loads: Vec<Receipt>,
    ) -> Self {
        let home = env.get("HOME").filter(|home| !home.is_empty());
        let (feeder, tick_loads) = home
            .map(|home| loaded::feeder(Path::new(home)))
            .unwrap_or_default();
        loads.extend(tick_loads);
        if let Some(load) = home
            .and_then(|home| fs::read(Path::new(home).join(CLEANUP_RECEIPT)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .and_then(|value| Receipt::decode(&value, &here, &[SITE]))
        {
            loads.push(load);
        }
        Self {
            env,
            here,
            now,
            feeder,
            feeder_stale: list.feeder_stale_seconds,
            agents: agents.and_then(|bytes| serde_json::from_slice(bytes).ok()),
            agents_stale: list.agents_stale_seconds,
            units: RefCell::default(),
            names,
            loads,
        }
    }

    pub(super) fn loaded<'b>(
        &'b self,
        source: &Source,
        key: &'b [String],
    ) -> Option<(Report, &'b str)> {
        let (host, stale_after) = match (source.file.as_str(), key) {
            (REGISTRY, [table, host, ..]) if table == "hosts" => (host.as_str(), self.agents_stale),
            (POLICY | MODEL | PROFILE, _) => (self.here(), self.feeder_freshness()),
            (SITE, _) => (self.here(), 2 * 86_400),
            _ => return None,
        };
        loaded::answer(
            &self.loads,
            &source.file,
            key,
            host,
            self.now.timestamp(),
            stale_after,
        )
        .map(|report| (report, host))
    }

    /// Give an active timer the full installed interval, including service and timer slack.
    fn feeder_freshness(&self) -> i64 {
        let span = |unit, property| {
            self.systemd(unit, property)
                .ok()
                .and_then(|(value, _)| value.split(", ").filter_map(seconds).reduce(f64::max))
        };
        let timer = "pg-feeder.timer";
        let period = span(timer, "OnUnitActiveUSec").or_else(|| span(timer, "OnUnitInactiveUSec"));
        let Some(period) = period else {
            return self.feeder_stale;
        };
        let grace = span(timer, "AccuracyUSec").unwrap_or(0.0)
            + span(timer, "RandomizedDelayUSec").unwrap_or(0.0)
            + span("pg-feeder.service", "TimeoutStartUSec").unwrap_or(0.0);
        self.feeder_stale.max((period + grace).ceil() as i64)
    }

    /// The publisher is a running service: it reports the environment it runs with.
    pub fn env(&self, name: &str, default: Option<&str>, presence_only: bool) -> Report {
        // Set to nothing means unset, as the publisher reads it.
        let value = self.env.get(name).map(String::as_str);
        let value = value.filter(|value| !value.is_empty()).or(default);
        let shown = if presence_only {
            presence(value)
        } else {
            value.unwrap_or("not set")
        };
        Ok((shown.into(), stamp(self.now)))
    }

    /// The computer this document is made on.
    pub fn here(&self) -> &str {
        &self.here
    }

    /// The computer whose feeder made the last tick.
    pub fn feeder_host(&self) -> Option<&str> {
        self.feeder.as_ref()?["host"].as_str()
    }

    /// The feeder's live setting, with what kept its last tick from starting anything.
    pub fn starts(&self, pointer: &str, host: Option<&str>) -> Report {
        let (value, at) = self.feeder(pointer, host)?;
        if value != "true" {
            return Ok((value, at));
        }
        let row = self.feeder.as_ref();
        match row.and_then(|row| row["dry_run"].as_bool()) {
            Some(false) => Ok((value, at)),
            Some(true) => {
                let held = row.and_then(|row| row["live"]["held_by"].as_str());
                let held = held.map_or_else(String::new, |held| format!(", held: {held}"));
                Ok((format!("{value}, dry run{held}"), at))
            }
            None => Err((
                "the feeder's last tick does not say whether it ran dry".into(),
                Some(at),
            )),
        }
    }

    /// The field of the feeder's last tick, with explicit nulls reported as unset.
    /// When provided, `host` names the computer the tick must be from.
    pub fn feeder(&self, pointer: &str, host: Option<&str>) -> Report {
        let Some(row) = &self.feeder else {
            return silent("the feeder has recorded no tick with its limits");
        };
        let reported = row["host"].as_str().unwrap_or_default();
        if host.is_some_and(|host| !same_host(host, reported, &self.names)) {
            return silent("the feeder of another computer does not report here");
        }
        let at = row["at"]
            .as_str()
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.with_timezone(&Utc));
        let Some(at) = at else {
            return silent("the feeder's last tick has no time");
        };
        let value = row.pointer(pointer).and_then(|value| match value {
            Value::Null => Some("not set".into()),
            value => text(value),
        });
        let Some(value) = value else {
            return silent("the feeder's last tick did not report this value");
        };
        let stale_after = self.feeder_freshness();
        if (self.now - at).num_seconds() > stale_after {
            let minutes = stale_after / 60;
            let reason = format!("the feeder last reported more than {minutes} minutes ago");
            return Err((reason, Some(stamp(at))));
        }
        Ok((value, stamp(at)))
    }

    /// Whether an agent list was published.
    pub fn listed(&self) -> bool {
        self.agents.is_some()
    }

    /// The agent list's computers, each under its name.
    pub fn computers(&self) -> Vec<(&str, &Value)> {
        self.agents
            .iter()
            .filter_map(|list| list["hosts"].as_array())
            .flatten()
            .filter_map(|host| Some((host["host"].as_str()?, host)))
            .collect()
    }

    /// The writer places that the agent list reports for one computer.
    pub fn places(&self, name: &str) -> Report {
        let Some((_, host)) = self
            .computers()
            .into_iter()
            .find(|(host, _)| same_host(host, name, &self.names))
        else {
            return silent("the spawner's agent list does not name this computer");
        };
        self.places_of(host)
    }

    /// The writer places that one computer's part of the agent list reports.
    pub fn places_of(&self, host: &Value) -> Report {
        // The numbers are those of the computer's last answer, whatever the age of its rows.
        let Some(at) = host["last_contact_at"].as_str().map(str::to_owned) else {
            return silent("the computer has not answered the spawner");
        };
        let answered = DateTime::parse_from_rfc3339(&at).ok();
        if answered.is_none_or(|at| (self.now - at.to_utc()).num_seconds() > self.agents_stale) {
            let minutes = self.agents_stale / 60;
            let reason = format!("the computer last answered more than {minutes} minutes ago");
            return Err((reason, Some(at)));
        }
        match text(&host["resources"]["places"]["allowed"]) {
            Some(places) => Ok((places, at)),
            None => Err((
                "the computer did not report its writer places".into(),
                Some(at),
            )),
        }
    }

    /// A property of a loaded unit; a timer must also be active.
    pub fn systemd(&self, unit: &str, property: &str) -> Report {
        let mut units = self.units.borrow_mut();
        let answer = units
            .entry(unit.to_owned())
            .or_insert_with(|| self.show(unit));
        let Some(answer) = answer else {
            return silent("the service manager did not answer");
        };
        if answer.get("LoadState").map(String::as_str) != Some("loaded") {
            return silent("this computer has no such unit");
        }
        if unit.ends_with(".timer")
            && answer.get("ActiveState").map(String::as_str) != Some("active")
        {
            return silent("the timer is not active");
        }
        match answer.get(property) {
            Some(value) => Ok((value.clone(), stamp(self.now))),
            None => silent("the service does not report this value"),
        }
    }

    /// Ask the service manager about one unit.
    fn show(&self, unit: &str) -> Unit {
        let mut command = Command::new("systemctl");
        command.args(["--user", "show", unit]);
        for property in [
            "LoadState",
            "ActiveState",
            "TimersMonotonic",
            "TimersCalendar",
            "AccuracyUSec",
            "RandomizedDelayUSec",
            "TimeoutStartUSec",
        ] {
            command.args(["-p", property]);
        }
        Some(properties(&self.run(command)?))
    }

    /// The calendar expression in the form systemd reports it.
    pub fn calendar(&self, expression: &str) -> Option<String> {
        let mut command = Command::new("systemd-analyze");
        command.args(["calendar", expression]);
        self.run(command)?.lines().find_map(|line| {
            let form = line.trim().strip_prefix("Normalized form:")?;
            Some(form.trim().to_owned())
        })
    }

    /// The output of a command that succeeded in time.
    fn run(&self, mut command: Command) -> Option<String> {
        command.env_clear().envs(self.env).stdin(Stdio::null());
        let output = pg_worker_core::host_command::capture_task(&mut command, ANSWER_LIMIT).ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }
}
