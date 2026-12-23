//! What the pass remembers so that one fact is told once: alerts per session, refused ready
//! markers and computers that do not answer.

use super::{
    decide::{Action, Decision},
    HostView, Watch, WatchHost,
};
use crate::session::restart::lifecycle::{read_json, write_json};
use serde_json::{json, Map, Value};
use std::{io, path::PathBuf};

/// Passes a computer may answer without a session list before one alert names it.
const UNVERIFIABLE_PASSES: u64 = 3;

/// The alerts already told. The file and its `name|session` keys are those of the Python
/// watchdog, so a change of the timer's command tells nothing twice.
pub(super) struct Seen {
    path: PathBuf,
    keys: Map<String, Value>,
}

impl Seen {
    /// The alerts told in earlier passes.
    pub(super) fn load(watch: &Watch<'_>) -> Self {
        let path = watch.ctx.state.join("ctx-watchdog.alerted.json");
        let keys = read_json(&path)
            .and_then(|doc| doc.as_object().cloned())
            .unwrap_or_default();
        Self { path, keys }
    }

    /// Deliver `line` unless `key` was told; the key is kept only when the line was stored.
    pub(super) fn once(&mut self, host: &dyn WatchHost, key: &str, line: &str) {
        if !self.keys.contains_key(key) && host.deliver(line) {
            self.keys.insert(key.to_owned(), json!(host.now() as u64));
        }
    }

    /// Whether `key` was told.
    pub(super) fn has(&self, key: &str) -> bool {
        self.keys.contains_key(key)
    }

    /// Remember `key` as told at `now`.
    pub(super) fn keep(&mut self, key: &str, now: f64) {
        self.keys.insert(key.to_owned(), json!(now as u64));
    }

    /// Tell `key` again the next time.
    pub(super) fn forget(&mut self, key: &str) {
        self.keys.remove(key);
    }

    /// Write the record of told alerts.
    pub(super) fn save(&self) -> io::Result<()> {
        write_json(&self.path, &Value::Object(self.keys.clone()))
    }
}

/// The words an alert ends with, by the reason code of the decision.
pub(super) fn hint(reason: &str) -> &'static str {
    match reason {
        "router-pair-problem" => "relaunch from the handoff with bin/fleet-launch --respawn",
        "launch-failed" | "runtime-defer" => {
            "check the recycle/launch records, then retry next beat"
        }
        "no-launch-spec" | "pair-problem" | "idle-no-marker" => "relaunch by hand",
        _ => "repair watchdog reason mapping",
    }
}

/// Answer a ready marker: keep its status file and, for a refusal, tell the session and the
/// router once per marker and reason. True when the refusal was told this way.
pub(super) fn ready_ack(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    seen: &mut Seen,
    name: &str,
    sid: &str,
    decision: &Decision,
) -> bool {
    // The hash of the marker the decision read: a marker replaced since keeps its own receipt.
    let Some(identity) = decision.marker.as_deref().filter(|_| !sid.is_empty()) else {
        return false;
    };
    let action = match decision.action {
        Action::Nothing => "none",
        Action::Skip => "skip",
        Action::Alert => "alert",
        Action::Recycle => "recycle",
    };
    let status = json!({"decision": action, "reason": decision.why, "ts": host.now()});
    if let Err(error) = write_json(
        &watch.guard.join(format!("{sid}.ready.status.json")),
        &status,
    ) {
        eprintln!("context-watchdog: ready acknowledgement failed: {error}");
    }
    if decision.action == Action::Skip {
        return false;
    }
    let (session, router) = match decision.reason {
        "" | "handoff-wait" => return true,
        "no-launch-spec" => (true, !decision.level.is_empty()),
        _ => (true, true),
    };
    let line = format!(
        "RECYCLE REFUSED: {} -> {}",
        decision.why,
        hint(decision.reason)
    );
    let key = |to: &str| format!("ack|{to}|{sid}|{identity}|{}", decision.reason);
    if router {
        seen.once(host, &key("router"), &format!("{name}: {line}"));
    }
    if session && !seen.has(&key("session")) {
        let role = crate::session::role_of(name);
        match host.tell_session(role, sid, &line) {
            Ok(()) => seen.keep(&key("session"), host.now()),
            Err(error) => eprintln!("context-watchdog: ready acknowledgement failed: {error}"),
        }
    }
    true
}

/// Alert once per computer and outage. The record is written before the alert goes out and
/// marked once the alert is stored; only a complete session list of the computer ends it.
pub(super) fn outages(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    views: &[(String, HostView)],
) -> io::Result<()> {
    let path = watch.ctx.state.join("context-watchdog.outages.json");
    let prior = read_json(&path)
        .and_then(|doc| doc.as_object().cloned())
        .unwrap_or_default();
    // A record ends only with the host's own session list: one left out of this pass stays.
    let mut now = prior.clone();
    let mut due = Vec::new();
    for (name, view) in views {
        let (kind, why, after) = match view {
            HostView::Rows(_) => {
                now.remove(name);
                continue;
            }
            HostView::Unreachable(why) => ("unreachable", why, 1),
            HostView::Unverifiable(why) => ("unverifiable", why, UNVERIFIABLE_PASSES),
        };
        let mut entry = prior
            .get(name)
            .filter(|entry| entry.is_object())
            .cloned()
            .unwrap_or_else(|| json!({"since": host.now() as u64, "passes": 0, "told": false}));
        let passes = entry["passes"].as_u64().unwrap_or(0).saturating_add(1);
        entry["passes"] = json!(passes);
        if entry["told"] != true && passes >= after {
            due.push((
                name.clone(),
                format!(
                    "host {name} {kind} since {} ({why}): its sessions are unknown, not dead; the other hosts are cared for [outage {name}-{}]",
                    entry["since"], entry["since"]
                ),
            ));
        }
        now.insert(name.clone(), entry);
    }
    let mut doc = Value::Object(now);
    if doc.as_object() != Some(&prior) {
        write_json(&path, &doc)?;
    }
    let mut told = false;
    for (name, line) in due {
        if host.deliver(&line) {
            doc[&name]["told"] = json!(true);
            told = true;
        }
    }
    if told {
        write_json(&path, &doc)?;
    }
    Ok(())
}
