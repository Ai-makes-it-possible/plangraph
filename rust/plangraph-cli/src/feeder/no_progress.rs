//! No-progress findings for failed ticks and sustained project standstills.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::{fs, io, path::Path};

const STANDSTILL_SECONDS: i64 = 3600;

/// Give adapter failures the finding used by feeder oversight.
pub(super) fn raise_no_progress(row: &mut Value) {
    if row["error"] == true {
        row["finding"] = json!("no_progress");
    }
}

/// Cause supported by a complete reading of the project and fleet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Cause {
    ModelUsedUp,
    NoSession,
    NoFreeComputer,
    WaitsForOwner,
}

impl Cause {
    /// The short explanation displayed on the Now page.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::ModelUsedUp => "Writer model budgets are used up",
            Self::NoSession => "No writer session",
            Self::NoFreeComputer => "No free computer",
            Self::WaitsForOwner => "All ready items wait for the owner",
        }
    }
}

/// One project after its sources were read. A pause ends its standstill.
#[derive(Clone)]
pub(crate) struct Reading {
    pub project: String,
    pub paused: bool,
    pub ready: Option<bool>,
    pub writer: bool,
    pub last_commit: Option<i64>,
    pub last_close: Option<i64>,
    pub cause: Cause,
}

/// The current finding for one project. Its start time identifies the standstill.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Alarm {
    pub project: String,
    pub since: i64,
    pub cause: Cause,
}

#[derive(Default, Deserialize, Serialize)]
struct Watch {
    since: i64,
    cause: Option<Cause>,
}

/// Persist one observation and one active alarm at most for each project.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct State(BTreeMap<String, Watch>);

impl State {
    /// Discard absent projects and advance watches in a complete project inventory.
    pub(crate) fn observe(&mut self, now: i64, readings: &[Reading]) -> Vec<Alarm> {
        let projects: BTreeSet<_> = readings
            .iter()
            .map(|reading| reading.project.as_str())
            .collect();
        self.0
            .retain(|project, _| projects.contains(project.as_str()));
        for reading in readings {
            if reading.paused || reading.ready == Some(false) || reading.writer {
                self.0.remove(&reading.project);
                continue;
            }
            if reading.ready.is_none() && !self.0.contains_key(&reading.project) {
                continue;
            }
            let watch = self
                .0
                .entry(reading.project.clone())
                .or_insert_with(|| Watch {
                    since: now,
                    cause: None,
                });
            if let Some(progress) = reading
                .last_commit
                .max(reading.last_close)
                .filter(|at| *at > watch.since && *at <= now)
            {
                watch.since = progress;
                watch.cause = None;
            }
            if reading.ready == Some(true) && now.saturating_sub(watch.since) >= STANDSTILL_SECONDS
            {
                watch.cause = Some(reading.cause);
            }
        }
        self.active()
    }

    /// Read the active alarms without inferring progress from an unread source.
    fn active(&self) -> Vec<Alarm> {
        self.0
            .iter()
            .filter_map(|(project, watch)| {
                Some(Alarm {
                    project: project.clone(),
                    since: watch.since,
                    cause: watch.cause?,
                })
            })
            .collect()
    }
}

/// Atomically update the finding history from a readable project inventory.
pub(crate) fn record(path: &Path, now: i64, readings: &[Reading]) -> io::Result<Vec<Alarm>> {
    let _lock = crate::atomic::try_lock(path)?;
    crate::atomic::regular(path)?;
    let mut state: State = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => State::default(),
        Err(error) => return Err(error),
    };
    let alarms = state.observe(now, readings);
    crate::atomic::write(path, &serde_json::to_vec(&state)?)?;
    Ok(alarms)
}

#[cfg(test)]
mod tests;
