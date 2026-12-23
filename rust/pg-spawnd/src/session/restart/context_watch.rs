//! `session-lifecycle context-watchdog`: the pass of the context watchdog. It reads each
//! configured computer separately, so one that does not answer is unknown and the others
//! are still cared for.

mod act;
#[cfg(test)]
mod compare_tests;
mod decide;
#[cfg(target_os = "linux")]
pub(super) mod machine;
mod notes;
#[cfg(test)]
mod outage_tests;
mod ready;
mod recover;
#[cfg(test)]
mod respawn_tests;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod tests;

use super::lifecycle::{lock_role, session_id, Ctx, Host, LockError};
use crate::session::role_of;
use decide::Action;
use notes::Seen;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

/// What one other computer of the fleet answered.
pub enum HostView {
    /// A complete session list: only this proves that a session is absent.
    Rows(Vec<Value>),
    /// No answer.
    Unreachable(String),
    /// It answered, but not with a session list.
    Unverifiable(String),
}

/// What the pass needs from the machine beyond the role lifecycle.
pub trait WatchHost: Host {
    /// Every configured other computer by name. Err: the configuration is unusable.
    fn other_hosts(&self) -> Result<Vec<(String, HostView)>, String>;
    /// Context fill of the newest main turn of a session of this computer.
    fn context_tokens(&self, session_id: &str) -> Option<u64>;
    /// Seconds since the session last wrote its transcript.
    fn idle_s(&self, session_id: &str) -> Option<f64>;
    /// Why the card checker refuses this card; None when it passes.
    fn card_problem(&self, card: &Path) -> Option<String>;
    /// One line into the session's fleet inbox.
    fn tell_session(&self, role: &str, session_id: &str, line: &str) -> io::Result<()>;
    /// Append one alert line and push it; false when it was not stored.
    fn deliver(&self, line: &str) -> bool;
}

/// The settings of a pass.
pub struct Watch<'a> {
    pub ctx: &'a Ctx,
    /// The context guard's state directory: ready markers, cap warnings, attended leases.
    pub guard: PathBuf,
    /// The router's data directory (the router role's default card).
    pub router: PathBuf,
    /// The fleet launch policy (context caps), if one is configured.
    pub policy: Option<Value>,
    /// Roles that must have a live session.
    pub roles: Vec<String>,
}

#[derive(Default)]
pub struct Opts {
    /// Act; without it the pass only prints what it would do.
    pub apply: bool,
    /// Look at this one local session and skip the fleet-wide steps.
    pub only_session: Option<String>,
}

/// The printed decisions and the exit code of one pass.
#[derive(Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub code: i32,
}

/// Run one pass. Err holds a fault of this computer or of the configuration: nothing that
/// needs a complete view is safe then, so the pass ends with exit 1.
pub fn pass(host: &dyn WatchHost, watch: &Watch<'_>, opts: &Opts) -> Report {
    let mut report = Report::default();
    if let Err(fault) = run(host, watch, opts, &mut report.lines) {
        report.lines.push(format!("context-watchdog: {fault}"));
        report.code = 1;
    }
    report
}

/// The pass behind `pass`; an error is a fault of this computer.
fn run(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    opts: &Opts,
    lines: &mut Vec<String>,
) -> Result<(), String> {
    let _pass = if opts.apply {
        match lock_role(&watch.ctx.state, "context-watchdog-pass") {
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
        .roster()
        .map_err(|e| format!("agents roster unreadable: {e}"))?;
    let views = host.other_hosts()?;
    let fleet_wide = opts.apply && opts.only_session.is_none();
    if fleet_wide {
        notes::outages(host, watch, &views).map_err(|e| format!("outage record: {e}"))?;
    }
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
    let mut live: Vec<&Value> = rows.iter().filter(|row| host.live(row)).collect();
    if let Some(only) = &opts.only_session {
        live.retain(|row| session_id(row) == only);
        if live.len() != 1 {
            return Err(format!("expected one live session for {only}"));
        }
    }
    let other_rows = views.iter().filter_map(|(_, view)| match view {
        HostView::Rows(rows) => Some(rows),
        _ => None,
    });
    let live_roles: BTreeSet<String> = live
        .iter()
        .copied()
        .chain(other_rows.flatten().filter(|row| recover::remote_live(row)))
        .map(|row| role_of(row["name"].as_str().unwrap_or_default()).to_owned())
        .collect();
    let mut seen = Seen::load(watch);
    let mut outcome = Ok(());
    if opts.only_session.is_none() {
        outcome = recover::recover(host, watch, &mut seen, &rows, &views, opts.apply, lines);
    }
    for row in &live {
        if outcome.is_err() {
            break;
        }
        outcome = session(
            host,
            watch,
            &mut seen,
            row,
            &live,
            &live_roles,
            opts.apply,
            lines,
        );
    }
    // What was already told is kept, whatever fault ended the pass.
    if opts.apply {
        seen.save().map_err(|e| format!("alert record: {e}"))?;
    }
    outcome
}

/// Decide one live session of this computer and act on the decision.
#[allow(clippy::too_many_arguments)]
fn session(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    seen: &mut Seen,
    row: &Value,
    live: &[&Value],
    live_roles: &BTreeSet<String>,
    apply: bool,
    lines: &mut Vec<String>,
) -> Result<(), String> {
    let name = decide::name_of(row);
    let sid = session_id(row);
    let decision = decide::decide(host, watch, row, live_roles);
    let acknowledged = apply && notes::ready_ack(host, watch, seen, name, sid, &decision);
    let dry = if apply { "" } else { " [dry-run]" };
    let why = &decision.why;
    if apply && act::retry_stop(host, watch, seen, name, row)? {
        return Ok(());
    }
    let skipped_at_cap = decision.action == Action::Skip && decision.level == "hard";
    if let Some(successor) = act::successor_of(watch, row, live) {
        let by = decide::name_of(successor);
        lines.push(format!(
            "{name}: STOP older duplicate; adopt {by} ({why}){dry}"
        ));
        if apply {
            if skipped_at_cap {
                skip_alert(host, seen, name, sid, why);
            }
            if !act::retire_pair(host, watch, row, successor)? {
                act::stop_failed(host, seen, name, sid);
            }
        }
        return Ok(());
    }
    let recycle = decision.action == Action::Recycle;
    match decision.action {
        Action::Nothing if why.is_empty() => {}
        Action::Skip if why.is_empty() => {}
        Action::Nothing => lines.push(format!("{name}: {why}")),
        Action::Skip => {
            lines.push(format!("{name}: skip ({why})"));
            if apply && skipped_at_cap && !acknowledged {
                skip_alert(host, seen, name, sid, why);
            }
        }
        Action::Alert => {
            lines.push(format!("{name}: ALERT ({why}){dry}"));
            if apply && !acknowledged {
                let line = format!("{name}: {why} -> {}", notes::hint(decision.reason));
                seen.once(host, &format!("{name}|{sid}"), &line);
            }
        }
        Action::Recycle => {
            let handoff = decision.handoff.clone().unwrap_or_default();
            let handoff = handoff.display();
            lines.push(format!("{name}: RECYCLE ({why}) handoff={handoff}{dry}"));
        }
    }
    if apply && recycle {
        lines.push(act::recycle(host, watch, seen, name, sid, &decision)?);
    }
    Ok(())
}

/// A session at the hard cap that the pass may not touch is told once.
fn skip_alert(host: &dyn WatchHost, seen: &mut Seen, name: &str, sid: &str, why: &str) {
    let block = if why.starts_with("live children") {
        "#children"
    } else {
        ""
    };
    let line = format!("{name}: skip at hard cap: {why} -> relaunch by hand");
    seen.once(host, &format!("{name}|{sid}{block}"), &line);
}
