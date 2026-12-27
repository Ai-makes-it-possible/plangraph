//! What the running services report. A file's value is never taken for a running one.
use super::{list::List, loaded::Loaded};
use crate::feeder::{same_host, Policy};
use chrono::{DateTime, SecondsFormat, Utc};
use pg_worker_core::private_words::PrivateWords;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const FEEDER_LOG: &str = ".local/state/plangraph/feeder/events.jsonl";
/// What the scheduled dry tick records; a live tick appends to the log.
const FEEDER_SHADOW: &str = ".local/state/plangraph/feeder/shadow.json";
/// The log grows without bound; the last ticks stand at its end.
const TAIL: u64 = 1 << 18;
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
    loaded: Loaded,
}

/// A time as the page reads it, to the whole second.
pub fn stamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub(super) use pg_worker_core::settings_report::presence;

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

/// Whether a row holds the limits its tick ran with.
fn limited(row: &Value) -> bool {
    row["limits"].as_object().is_some_and(|l| !l.is_empty())
}

/// The time of a tick row.
fn ticked(row: &Value) -> Option<DateTime<Utc>> {
    let at = DateTime::parse_from_rfc3339(row["at"].as_str()?).ok()?;
    Some(at.to_utc())
}

/// The newest tick in the log of the live feeder.
fn logged_tick(home: &Path) -> Option<Value> {
    let mut file = fs::File::open(home.join(FEEDER_LOG)).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    String::from_utf8_lossy(&tail)
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(limited)
}

/// The newest tick the scheduled shadow feeder recorded, its time written as the log writes it.
fn shadow_tick(home: &Path) -> Option<Value> {
    let bytes = fs::read(home.join(FEEDER_SHADOW)).ok()?;
    let samples: Vec<Value> = serde_json::from_slice(&bytes).ok()?;
    let mut row = samples.into_iter().rev().find(limited)?;
    row["at"] = stamp(DateTime::from_timestamp(row["at"].as_i64()?, 0)?).into();
    Some(row)
}

/// The newest tick, live or scheduled, that holds its limits.
fn last_tick(home: &Path) -> Option<Value> {
    [logged_tick(home), shadow_tick(home)]
        .into_iter()
        .flatten()
        .max_by_key(ticked)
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
        words: &PrivateWords,
    ) -> Self {
        let home = env.get("HOME").filter(|home| !home.is_empty());
        let feeder = home.and_then(|home| last_tick(Path::new(home)));
        let agents = agents.and_then(|bytes| serde_json::from_slice(bytes).ok());
        let site = home.and_then(|home| crate::oversight::host_load_observation(Path::new(home)));
        let loaded = Loaded::new(agents.as_ref(), [feeder.as_ref(), site.as_ref()], words);
        Self {
            env,
            here,
            now,
            feeder,
            feeder_stale: list.feeder_stale_seconds,
            agents,
            agents_stale: list.agents_stale_seconds,
            units: RefCell::default(),
            names,
            loaded,
        }
    }

    /// The latest eligible report for a key in a loaded file.
    pub(super) fn loaded(
        &self,
        source: &super::list::Source,
        key: &[String],
    ) -> Option<(Report, Option<&str>)> {
        self.loaded
            .answer(&source.file, key, &self.here, source.profile, self.now)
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
        if (self.now - at).num_seconds() > self.feeder_stale {
            let minutes = self.feeder_stale / 60;
            let reason = format!("the feeder last reported more than {minutes} minutes ago");
            return Err((reason, Some(stamp(at))));
        }
        let value = row.pointer(pointer).and_then(|value| match value {
            Value::Null => Some("not set".into()),
            value => text(value),
        });
        match value {
            Some(value) => Ok((value, stamp(at))),
            None => Err((
                "the feeder's last tick did not report this value".into(),
                Some(stamp(at)),
            )),
        }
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

/// When the list last heard of a computer, or why it does not reach it.
pub fn reached(host: &Value) -> Result<String, (String, Option<String>)> {
    let collected = host["collected_at"].as_str();
    match collected {
        Some(at) if host["readable"] == true && host["stale"] != true => Ok(at.into()),
        _ => Err((
            "the spawner's agent list does not reach this computer".into(),
            collected
                .or(host["last_contact_at"].as_str())
                .map(str::to_owned),
        )),
    }
}

/// `Name=value` lines; a timer's `{ OnBootUSec=2min ; … }` gives the name inside the braces.
fn properties(text: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::<String, String>::new();
    for line in text.lines() {
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let (name, value) = match value.strip_prefix("{ ") {
            Some(inner) => match inner.split(" ;").next().and_then(|p| p.split_once('=')) {
                Some(pair) => pair,
                None => continue,
            },
            None => (name, value),
        };
        found
            .entry(name.into())
            .and_modify(|all| *all = format!("{all}, {value}"))
            .or_insert_with(|| value.into());
    }
    found
}
