//! What the pass does to sessions: recycle a ready one, retry a stop that failed and see a
//! successor that is already there. Launch, confirmation and stop are the ready step's own
//! (`successor::run`), so both paths start a role the same way.

use super::{
    decide::{complete, spec_for, Decision},
    notes::Seen,
    Watch, WatchHost,
};
use crate::session::{
    paths::resolve,
    restart::{
        lifecycle::{
            counter_of, read_json, session_id, started_at, stop_verified, write_json, Host,
        },
        retire::retire_older,
        successor::{self, Outcome},
    },
    role_of,
};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    io,
    path::{Path, PathBuf},
};

/// A launch recorded this long ago with no outcome is given up and may be tried again.
const UNKNOWN_OUTCOME_S: f64 = 600.0;

/// The ready step's view of the machine, with its alerts held back so that one fact is told
/// once although the pass runs every few minutes.
pub(super) struct Held<'a> {
    host: &'a dyn WatchHost,
    alerts: RefCell<Vec<String>>,
    /// When set, the only sessions the step is shown.
    only: Option<[String; 2]>,
    /// Why the latest roster read failed, if it did: a step that ends so has not seen this
    /// computer.
    blind: RefCell<Option<String>>,
}

impl<'a> Held<'a> {
    /// A step on `host`, shown `only` these sessions when given.
    pub(super) fn new(host: &'a dyn WatchHost, only: Option<[String; 2]>) -> Self {
        Self {
            host,
            only,
            alerts: RefCell::default(),
            blind: RefCell::default(),
        }
    }

    /// Why the step could not see this computer at its latest look.
    pub(super) fn blind(&self) -> Option<String> {
        let why = self.blind.borrow();
        why.as_ref()
            .map(|why| format!("agents roster unreadable: {why}"))
    }
}

impl Host for Held<'_> {
    /// The roster of the machine.
    fn roster(&self) -> io::Result<Vec<Value>> {
        let rows = self.host.roster();
        *self.blind.borrow_mut() = rows.as_ref().err().map(ToString::to_string);
        let mut rows = rows?;
        if let Some(only) = &self.only {
            rows.retain(|row| only.iter().any(|id| id == session_id(row)));
        }
        Ok(rows)
    }
    /// Liveness as the machine judges it.
    fn live(&self, row: &Value) -> bool {
        self.host.live(row)
    }
    /// Run through the machine.
    fn run(&self, argv: &[String]) -> io::Result<(i32, String)> {
        self.host.run(argv)
    }
    /// Run through the machine, keeping stderr apart.
    fn run_captured(&self, argv: &[String]) -> io::Result<(i32, String, String)> {
        self.host.run_captured(argv)
    }
    /// The machine's turn evidence.
    fn assistant_turn(&self, session_id: &str) -> bool {
        self.host.assistant_turn(session_id)
    }
    /// The machine's attended mark.
    fn attended(&self, session_id: &str, window_s: u64) -> bool {
        self.host.attended(session_id, window_s)
    }
    /// The machine's handoff check.
    fn handoff_check(&self) -> Result<(), String> {
        self.host.handoff_check()
    }
    /// Hold the alert back for the pass to tell once.
    fn alert(&self, line: &str) {
        self.alerts.borrow_mut().push(line.to_owned());
    }
    /// The machine's clock.
    fn now(&self) -> f64 {
        self.host.now()
    }
    /// The machine's wait.
    fn wait(&self, seconds: f64) {
        self.host.wait(seconds);
    }
}

/// Where the recycle of one old session is recorded.
fn record_path(watch: &Watch<'_>, sid: &str) -> PathBuf {
    watch.ctx.state.join("recycle").join(format!("{sid}.json"))
}

/// A younger live session of the row's role in the same checkout: an earlier recycle's
/// successor. Numbered writers run beside each other and never replace one another.
pub(super) fn successor_of<'a>(
    watch: &Watch<'_>,
    row: &Value,
    live: &[&'a Value],
) -> Option<&'a Value> {
    let role = role_of(row["name"].as_str().unwrap_or_default());
    let (spec_role, spec) = spec_for(&watch.ctx.state, row);
    let spec = spec.filter(complete)?;
    if role == "writer" || counter_of(row, &spec_role).is_none() || started_at(row) <= 0.0 {
        return None;
    }
    let checkout = |row: &Value| row["cwd"].as_str().map(|cwd| resolve(Path::new(cwd)));
    let recorded = spec["cwd"].as_str().map(|cwd| resolve(Path::new(cwd)));
    let same_checkout =
        |other: &Value| checkout(other).is_some_and(|cwd| Some(&cwd) == recorded.as_ref());
    if !same_checkout(row) && spec["session_id"] != session_id(row) {
        return None;
    }
    live.iter()
        .copied()
        .filter(|other| {
            session_id(other) != session_id(row)
                && started_at(other) > started_at(row)
                && counter_of(other, &spec_role).is_some()
                && other["kind"] == "background"
                && same_checkout(other)
        })
        .max_by(|a, b| started_at(a).total_cmp(&started_at(b)))
}

/// Stop this row, the older of it and its successor. The retirement is shown only the two, so
/// a session of the role in another checkout is never stopped with them. False when a stop did
/// not take; Err when the roster cannot be read.
pub(super) fn retire_pair(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    row: &Value,
    successor: &Value,
) -> Result<bool, String> {
    let only = Some([row, successor].map(|r| session_id(r).to_owned()));
    let pair = Held::new(host, only);
    let role = [spec_for(&watch.ctx.state, row).0];
    let retired = retire_older(&pair, watch.ctx, &role)
        .map_err(|error| format!("agents roster unreadable: {error}"))?;
    pair.blind()
        .map_or_else(|| Ok(retired.iter().all(|r| r.failed.is_empty())), Err)
}

/// A confirmed successor whose predecessor would not stop: try the stop again. `Ok(true)` when
/// the row was such a predecessor, whatever came of it; Err when this computer's roster cannot
/// be read, so nothing is stopped.
pub(super) fn retry_stop(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    seen: &mut Seen,
    name: &str,
    row: &Value,
) -> Result<bool, String> {
    let sid = session_id(row);
    let path = record_path(watch, sid);
    let Some(mut record) = read_json(&path).filter(|r| {
        r["status"] == "confirmed" && r["replacement"].is_string() && r["stop_status"] != "stopped"
    }) else {
        return Ok(false);
    };
    let successor = record["replacement"].as_str().unwrap_or_default();
    // The pass's list is older and may hold one session only: look again right before a stop.
    let rows = host
        .roster()
        .map_err(|e| format!("agents roster unreadable: {e}"))?;
    if !rows
        .iter()
        .any(|row| session_id(row) == successor && host.live(row))
    {
        // A marker written after the failed cutover starts a new recycle.
        let marker = read_json(&watch.guard.join(format!("{sid}.ready.json")));
        if marker.is_some_and(|m| m["ts"] != record["marker_ts"]) {
            return Ok(false);
        }
        let line =
            format!("{name}: confirmed replacement no longer live; old session kept running");
        seen.once(host, &format!("{name}|{sid}|gone"), &line);
        return Ok(true);
    }
    let window = spec_for(&watch.ctx.state, row)
        .1
        .and_then(|spec| spec["attended_window_s"].as_u64())
        .unwrap_or(1800);
    if host.attended(sid, window) {
        return Ok(true);
    }
    let step = Held::new(host, None);
    let stopped = stop_verified(&step, sid);
    record["stop_status"] = json!(if stopped { "stopped" } else { "failed" });
    if let Err(error) = write_json(&path, &record) {
        eprintln!("context-watchdog: recycle record write failed: {error}");
    }
    if !stopped {
        stop_failed(host, seen, name, sid);
    }
    step.blind().map_or(Ok(true), Err)
}

/// Tell once that an old session would not stop.
pub(super) fn stop_failed(host: &dyn WatchHost, seen: &mut Seen, name: &str, sid: &str) {
    let line = format!(
        "{name}: stop failed; the replacement keeps running -> stop the old session by hand"
    );
    seen.once(host, &format!("{name}|{sid}|stop"), &line);
}

/// Recycle one ready session and return the line to print. Err is a fault of this computer:
/// its roster, its role lock or a launch record. A stop that was due stays pending.
pub(super) fn recycle(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    seen: &mut Seen,
    name: &str,
    sid: &str,
    decision: &Decision,
) -> Result<String, String> {
    let Some(checked) = &decision.checked else {
        return Ok(format!("{name}: WAIT no checked pair; no launch"));
    };
    let marker_path = watch.guard.join(format!("{sid}.ready.json"));
    let marker_ts = read_json(&marker_path).map_or(Value::Null, |m| m["ts"].clone());
    let path = record_path(watch, sid);
    let prior = read_json(&path).filter(|r| r["old_sid"] == sid && r["marker_ts"] == marker_ts);
    if let Some(prior) = prior {
        if prior["status"] == "confirmed" {
            return Ok(format!(
                "{name}: WAIT marker already recorded; no second launch"
            ));
        }
        if prior["status"] == "launching" {
            let age = host.now() - prior["attempt_ts"].as_f64().unwrap_or_else(|| host.now());
            if age < UNKNOWN_OUTCOME_S {
                return Ok(format!(
                    "{name}: WAIT a launch is under way; no second launch"
                ));
            }
        }
    }
    let mut record = json!({"old_sid": sid, "name": name, "marker_ts": marker_ts,
        "attempt_ts": host.now(), "status": "launching"});
    // Durable before the side effect: a crash after the launch must not launch at once again.
    if let Err(error) = write_json(&path, &record) {
        let line = format!("{name}: recycle record write failed: {error}; no launch");
        seen.once(host, &format!("{name}|{sid}|record"), &line);
        return Err(line);
    }
    let held = Held::new(host, None);
    let outcome = successor::run_checked(&held, watch.ctx, &marker_path, checked);
    let mut fault = held.blind().map(|why| format!("{name}: {why}"));
    for alert in held.alerts.into_inner() {
        // The stop's key is the one the retry of a later pass uses: one fact, one alert.
        let key = if alert.contains("still live after the stop") {
            format!("{name}|{sid}|stop")
        } else {
            format!("{name}|{sid}|launch|{marker_ts}")
        };
        seen.once(host, &key, &alert);
    }
    let line = match outcome {
        Outcome::Started(successor) => {
            // An unreadable roster proves no stop: it stays pending and the fault is raised.
            let old_live = match host.roster() {
                Ok(rows) => rows.iter().any(|r| session_id(r) == sid && host.live(r)),
                Err(error) => {
                    fault = Some(format!(
                        "{name}: successor {successor} started; agents roster unreadable: {error}"
                    ));
                    true
                }
            };
            record["status"] = json!("confirmed");
            record["replacement"] = json!(successor);
            record["stop_status"] = json!(if old_live { "failed" } else { "stopped" });
            format!("{name}: recycled, successor {successor}")
        }
        Outcome::Skipped(why) => {
            record["status"] = json!("failed");
            format!("{name}: WAIT {why}")
        }
        Outcome::Failed(why) => {
            record["status"] = json!("failed");
            format!("{name}: recycle failed, the session was not stopped: {why}")
        }
        Outcome::Fault(why) => {
            record["status"] = json!("failed");
            fault = Some(format!("{name}: {why}"));
            String::new()
        }
    };
    if let Err(error) = write_json(&path, &record) {
        eprintln!("context-watchdog: recycle record write failed: {error}");
    }
    fault.map_or(Ok(line), Err)
}
