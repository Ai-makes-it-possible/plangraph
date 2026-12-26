//! Which projects stand still: ready items and no writer for an hour.
use super::inputs::Work;
use super::HOUR;
use crate::oversight::finding::{Remind, Severity, Signal};
use crate::oversight::writers::{Activity, Writer};
use crate::site::config::Project;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// What one reading knows.
pub(super) struct Readings<'a> {
    pub projects: &'a BTreeMap<String, Project>,
    /// `None` when the Keeper cannot be read.
    pub work: Option<&'a Work>,
    /// The writers of the computers that answered.
    pub writers: &'a [Writer],
    pub activity: &'a [Activity],
    /// Every computer answered, so a missing writer means there is none.
    pub complete: bool,
    pub notes: &'a [String],
}

#[derive(Default)]
pub(super) struct Verdict {
    pub signals: Vec<Signal>,
    /// The first reading without a writer of each project that has ready items.
    pub since: BTreeMap<String, i64>,
    /// Subjects seen to be over, also while something else cannot be read.
    pub cleared: Vec<String>,
}

/// Whether a writer or an activity belongs to the project.
fn belongs(
    name: &str,
    entry: Option<&Project>,
    project: Option<&str>,
    repository: Option<&str>,
) -> bool {
    // An entry without a repository stands for the repository of its own name.
    let wanted = entry.map(|entry| entry.repository.as_deref().unwrap_or(name));
    project == Some(name)
        || wanted.zip(repository).is_some_and(|(wanted, found)| {
            let found = match wanted.contains('/') {
                true => found,
                false => found.rsplit('/').next().unwrap_or(found),
            };
            wanted.eq_ignore_ascii_case(found)
        })
}

pub(super) fn stamp(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map_or_else(
        || at.to_string(),
        |at| at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    )
}

/// The latest thing that happened to a project, which excuses nothing.
fn last_activity(readings: &Readings<'_>, name: &str) -> Option<(String, i64)> {
    let entry = readings.projects.get(name);
    let changed = readings
        .work
        .and_then(|work| work.changed.get(name))
        .map(|at| ("state change".to_owned(), *at));
    readings
        .activity
        .iter()
        .filter(|row| {
            belongs(
                name,
                entry,
                row.project.as_deref(),
                row.repository.as_deref(),
            )
        })
        .map(|row| (row.kind.clone(), row.at))
        .chain(changed)
        .max_by_key(|(_, at)| *at)
}

fn urgent(name: &str, summary: &str, remind: Remind, evidence: Value) -> Signal {
    let mut signal = Signal::new(&format!("project:{name}"), Severity::Urgent, summary);
    signal.remind = Some(remind);
    signal.evidence = evidence;
    signal
}

fn standing(readings: &Readings<'_>, name: &str, ready: usize, since: i64) -> Signal {
    let last = last_activity(readings, name);
    let text = last.as_ref().map_or_else(
        || "none seen".to_owned(),
        |(kind, at)| format!("{kind} at {}", stamp(*at)),
    );
    let summary = format!(
        "{name} stands still: {ready} items ready, no writer since {}; last activity {text}",
        stamp(since)
    );
    let evidence = json!({"project":name,"ready":ready,"no_writer_since":stamp(since),
        "last_activity":last,"notes":readings.notes});
    urgent(name, &summary, Remind::Hourly, evidence)
}

/// Judge every project of the site table, of the Keeper's ready work and of the last reading.
pub(super) fn judge(readings: &Readings<'_>, prior: &BTreeMap<String, i64>, now: i64) -> Verdict {
    let mut names: BTreeSet<&str> = readings.projects.keys().map(String::as_str).collect();
    names.extend(prior.keys().map(String::as_str));
    if let Some(work) = readings.work {
        names.extend(work.ready.keys().map(String::as_str));
    }
    let mut verdict = Verdict::default();
    for name in names {
        let entry = readings.projects.get(name);
        let ready = readings
            .work
            .map(|work| work.ready.get(name).copied().unwrap_or(0));
        if entry.is_none() && ready.is_some_and(|ready| ready > 0) {
            let summary = format!(
                "{name} is not configured: {} items ready and no [projects.{name}] in the site file",
                ready.unwrap_or(0)
            );
            let evidence = json!({"project":name,"ready":ready});
            let signal = urgent(name, &summary, Remind::Full, evidence);
            verdict.signals.push(signal);
            continue;
        }
        let written = readings.writers.iter().any(|writer| {
            belongs(
                name,
                entry,
                writer.project.as_deref(),
                writer.repository.as_deref(),
            )
        });
        let paused = entry.is_some_and(|entry| entry.paused);
        if written || paused || ready == Some(0) {
            verdict.cleared.push(format!("project:{name}"));
            continue;
        }
        // With the Keeper unreadable only a clock that already runs goes on.
        let Some(ready) = ready else {
            if let Some(since) = prior.get(name) {
                verdict.since.insert(name.into(), *since);
            }
            continue;
        };
        let since = prior.get(name).copied().unwrap_or(now);
        verdict.since.insert(name.into(), since);
        if readings.complete && now.saturating_sub(since) >= HOUR {
            verdict.signals.push(standing(readings, name, ready, since));
        }
    }
    verdict
}
