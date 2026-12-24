//! What the pass remembers so that one fact is told once: alerts per session and computers
//! that do not answer.

use super::{HostView, Watch, WatchHost};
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
    pub(super) fn load(watch: &Watch) -> Self {
        let path = watch.state.join("ctx-watchdog.alerted.json");
        let keys = read_json(&path)
            .and_then(|doc| doc.as_object().cloned())
            .unwrap_or_default();
        Self { path, keys }
    }

    /// Deliver `line` unless `key` was told; the key is kept only when the line was stored.
    pub(super) fn once(&mut self, host: &dyn WatchHost, key: &str, line: &str) {
        if !self.keys.contains_key(key) && host.deliver(line) {
            self.keys
                .insert(key.to_owned(), json!(host.unix_time() as u64));
        }
    }

    /// Write the record of told alerts.
    pub(super) fn save(&self) -> io::Result<()> {
        write_json(&self.path, &Value::Object(self.keys.clone()))
    }
}

/// The words an alert ends with, by the reason code of the decision.
pub(super) fn hint(reason: &str) -> &'static str {
    match reason {
        "no-launch-spec" | "idle-no-marker" => "relaunch by hand",
        _ => "repair watchdog reason mapping",
    }
}

/// Alert once per computer and outage. The record is written before the alert goes out and
/// marked once the alert is stored; only a complete session list of the computer ends it.
pub(super) fn outages(
    host: &dyn WatchHost,
    watch: &Watch,
    views: &[(String, HostView)],
) -> io::Result<()> {
    let path = watch.state.join("context-watchdog.outages.json");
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
            .unwrap_or_else(
                || json!({"since": host.unix_time() as u64, "passes": 0, "told": false}),
            );
        let passes = entry["passes"].as_u64().unwrap_or(0).saturating_add(1);
        entry["passes"] = json!(passes);
        if entry["told"] != true && passes >= after {
            due.push((
                name.clone(),
                format!(
                    "host {name} {kind} since {} ({why}): its sessions are unknown, not dead; the other hosts are still read [outage {name}-{}]",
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
