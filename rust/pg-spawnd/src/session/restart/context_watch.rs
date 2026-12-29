//! `session-lifecycle context-watchdog`: one pass of the context watchdog. It reads each
//! configured computer separately, so one that does not answer is unknown and the others are
//! still read. It alerts, and it recycles a session of this computer whose handoff is ready.

#[cfg(test)]
mod compare_tests;
#[cfg(target_os = "linux")]
mod daemon;
#[cfg(all(test, target_os = "linux"))]
mod daemon_tests;
mod decide;
#[cfg(target_os = "linux")]
pub(super) mod machine;
mod notes;
#[cfg(test)]
mod outage_tests;
mod recycle;
#[cfg(test)]
mod recycle_tests;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod tests;

use super::{
    lifecycle::{lock_role, session_id, LockError},
    successor::Outcome,
};
use crate::session::role_of;
use decide::Action;
use notes::Seen;
use recycle::Around;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

/// What says whether a background row of this computer has a worker.
#[derive(Clone, Debug, Default)]
pub enum Background {
    /// The daemon roster names the workers.
    #[default]
    Known,
    /// No roster and no daemon: a background record has no worker.
    NoDaemon,
    /// A background record cannot be judged, for this reason.
    Silent(String),
}

/// What one other computer of the fleet answered.
pub enum HostView {
    /// A complete session list: only this proves that a session is absent.
    Rows(Vec<Value>),
    /// No answer.
    Unreachable(String),
    /// It answered, but not with a session list.
    Unverifiable(String),
}

/// What the pass reads of the machine, where its alerts go, and the one thing it can start.
pub trait WatchHost {
    /// The sessions of this computer. Err: they cannot all be judged.
    fn sessions(&self) -> io::Result<Vec<Value>>;
    /// Whether the session of this row runs.
    fn is_running(&self, row: &Value) -> bool;
    /// Unix seconds.
    fn unix_time(&self) -> f64;
    /// Every configured other computer by name. Err: the configuration is unusable.
    fn other_hosts(&self) -> Result<Vec<(String, HostView)>, String>;
    /// Context fill of the newest main turn of a session of this computer.
    fn context_tokens(&self, session_id: &str) -> Option<u64>;
    /// Seconds since the session last wrote its transcript.
    fn idle_s(&self, session_id: &str) -> Option<f64>;
    /// Append one alert line and push it; false when it was not stored.
    fn deliver(&self, line: &str) -> bool;
    /// What the daemon says about background rows, as of the latest `sessions`.
    fn background(&self) -> Background;
    /// Start the successor that this ready marker names and stop the ready session.
    fn recycle(&self, marker: &Path) -> Outcome;
}

/// The settings of a pass.
pub struct Watch {
    /// The routing state directory: launch and stop records, alert records, the pass lock.
    pub state: PathBuf,
    /// The context guard's state directory: ready markers, cap warnings, attended leases.
    pub guard: PathBuf,
    /// The fleet launch policy (context caps), if one is configured.
    pub policy: Option<Value>,
}

/// The printed decisions and the exit code of one pass.
#[derive(Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub code: i32,
}

/// Run one pass; without `apply` it only prints. A fault of this computer or of the
/// configuration ends the pass with exit 1.
pub fn pass(host: &dyn WatchHost, watch: &Watch, apply: bool) -> Report {
    let mut report = Report::default();
    if let Err(fault) = run(host, watch, apply, &mut report.lines) {
        report.lines.push(format!("context-watchdog: {fault}"));
        report.code = 1;
    }
    report
}

/// The pass behind `pass`; an error is a fault of this computer.
fn run(
    host: &dyn WatchHost,
    watch: &Watch,
    apply: bool,
    lines: &mut Vec<String>,
) -> Result<(), String> {
    let _pass = if apply {
        match lock_role(&watch.state, "context-watchdog-pass") {
            Ok(lock) => Some(lock),
            Err(LockError::Busy) => {
                lines.push("context-watchdog: another pass is running".to_owned());
                return Ok(());
            }
            Err(LockError::Io(e)) => return Err(format!("pass lock unusable: {e}")),
        }
    } else {
        None
    };
    let rows = host
        .sessions()
        .map_err(|e| format!("agents roster unreadable: {e}"))?;
    let views = host.other_hosts()?;
    if apply {
        notes::outages(host, watch, &views).map_err(|e| format!("outage record: {e}"))?;
    }
    let background = host.background();
    let unknown: Vec<&str> = views
        .iter()
        .filter(|(_, view)| !matches!(view, HostView::Rows(_)))
        .map(|(name, _)| name.as_str())
        .collect();
    if !unknown.is_empty() {
        lines.push(format!(
            "context-watchdog: hosts unknown, their sessions are not checked: {}",
            unknown.join(", ")
        ));
    }
    let live: Vec<&Value> = rows.iter().filter(|row| host.is_running(row)).collect();
    let unjudged = records(host, &rows, &background, lines);
    let mut elsewhere = unjudged;
    for (computer, view) in &views {
        let HostView::Rows(rows) = view else { continue };
        for row in rows {
            if row["ended_record"] == true {
                let why = "has no worker there: counted as ended";
                lines.push(record_line(&format!("{computer} "), row, why));
            } else if remote_live(row) {
                elsewhere.push(row);
            }
        }
    }
    let live_roles: BTreeSet<String> = live
        .iter()
        .chain(&elsewhere)
        .map(|row| role_of(row["name"].as_str().unwrap_or_default()).to_owned())
        .collect();
    let around = Around { unknown, elsewhere };
    let mut seen = Seen::load(watch);
    for row in &live {
        if session(host, watch, &mut seen, row, &live_roles, apply, lines) == Action::Recycle {
            recycle::recycle(host, watch, &mut seen, row, &around, apply, lines)
                .map_err(|e| format!("recycle record: {e}"))?;
        }
    }
    if apply {
        seen.save().map_err(|e| format!("alert record: {e}"))?;
    }
    Ok(())
}

/// Report each background record of this computer that has no readable worker, by itself.
/// Returns those that cannot be judged: their roles wait.
fn records<'a>(
    host: &dyn WatchHost,
    rows: &'a [Value],
    background: &Background,
    lines: &mut Vec<String>,
) -> Vec<&'a Value> {
    let why = match background {
        Background::Known => return Vec::new(),
        Background::NoDaemon => {
            "has no worker (no daemon roster, no daemon running): counted as ended".to_owned()
        }
        Background::Silent(why) => format!("cannot be judged ({why}): its role waits"),
    };
    let unread: Vec<&Value> = rows
        .iter()
        .filter(|row| daemon::background(row) && !host.is_running(row))
        .collect();
    lines.extend(unread.iter().map(|row| record_line("", row, &why)));
    if matches!(background, Background::Silent(_)) {
        return unread;
    }
    Vec::new()
}

/// The line that reports one record by its name and short session id.
fn record_line(place: &str, row: &Value, why: &str) -> String {
    let id: String = session_id(row).chars().take(8).collect();
    format!("{place}{}: record {id} {why}", decide::name_of(row))
}

/// A row of another computer counts as live unless it says that it ended: its processes
/// cannot be checked from here.
pub(super) fn remote_live(row: &Value) -> bool {
    row["ended_record"] != true
        && (row["status"].as_str().is_some_and(|s| !s.is_empty()) && row["state"] != "done"
            || matches!(row["state"].as_str(), Some("working" | "blocked")))
}

/// Find the recorded computer among the ones that gave no verifiable roster.
pub(super) fn unknown_placement<'a>(
    place: Option<&str>,
    mut unknown: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    let place = place?;
    unknown.find(|host| crate::session::placement::name_is_local(place, host))
}

/// Decide one live session of this computer; print the decision and tell its alert once.
/// A session to recycle is left to the recycle step.
fn session(
    host: &dyn WatchHost,
    watch: &Watch,
    seen: &mut Seen,
    row: &Value,
    live_roles: &BTreeSet<String>,
    apply: bool,
    lines: &mut Vec<String>,
) -> Action {
    let name = decide::name_of(row);
    let sid = session_id(row);
    let decision = decide::decide(host, watch, row, live_roles);
    let dry = if apply { "" } else { " [dry-run]" };
    let why = &decision.why;
    match decision.action {
        Action::Recycle => {}
        Action::Nothing | Action::Skip if why.is_empty() => {}
        Action::Nothing => lines.push(format!("{name}: {why}")),
        Action::Skip => {
            lines.push(format!("{name}: skip ({why})"));
            if apply && decision.level == "hard" {
                skip_alert(host, seen, name, sid, why);
            }
        }
        Action::Alert => {
            lines.push(format!("{name}: ALERT ({why}){dry}"));
            if apply {
                let line = format!("{name}: {why} -> {}", notes::hint(decision.reason));
                seen.once(host, &format!("{name}|{sid}"), &line);
            }
        }
    }
    decision.action
}

/// A session at the hard cap that the pass skips is told once.
fn skip_alert(host: &dyn WatchHost, seen: &mut Seen, name: &str, sid: &str, why: &str) {
    let block = if why.starts_with("live children") {
        "#children"
    } else {
        ""
    };
    let line = format!("{name}: skip at hard cap: {why} -> relaunch by hand");
    seen.once(host, &format!("{name}|{sid}{block}"), &line);
}
