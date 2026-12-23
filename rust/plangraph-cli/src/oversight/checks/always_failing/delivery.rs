//! One incident per group on the item that owns it, and one note when the group ends.
use super::{reason, tracks, Groups, Incidents};
use crate::ci_watch::keeper;
use crate::feeder::{SlowKeeper, Transport};
use serde_json::Value;
use std::collections::BTreeMap;

/// The Keeper of this host's environment.
pub(super) struct Live<'a>(pub &'a BTreeMap<String, String>);

impl Incidents for Live<'_> {
    fn items(&mut self) -> Result<Vec<Value>, String> {
        let mut snapshot = SlowKeeper {
            env: self.0,
            max_time_secs: 10,
        }
        .call(
            "snapshot?fmt=json&fields=state,description,note,incidents&blocks=items",
            None,
        )?;
        match snapshot["items"].take() {
            Value::Array(items) => Ok(items),
            _ => Err("keeper snapshot missing items".into()),
        }
    }

    fn incident(&mut self, key: &str, text: &str) -> Result<(), String> {
        keeper::http(self.0)?.incident(key, text)
    }
}

/// The item whose history holds the group's incident with no end note after it.
fn open_on<'a>(items: &'a [Value], opened: &str, ended: &str) -> Option<&'a str> {
    items.iter().find_map(|item| {
        let last = item["incidents"]
            .as_array()?
            .iter()
            .rev()
            .filter_map(|incident| incident["text"].as_str()?.lines().next())
            .find(|line| *line == opened || *line == ended)?;
        item["key"].as_str().filter(|_| last == opened)
    })
}

/// The open item that declares the cause or the failed unit, by the friction signature.
fn owner<'a>(items: &'a [Value], unit: &str, cause: &str) -> Option<&'a str> {
    let failed_unit = reason(&format!("failed systemd unit {unit}"));
    items
        .iter()
        .filter(|item| !matches!(item["state"].as_str(), Some("done" | "cancelled")))
        .filter(|item| tracks(item, cause) || tracks(item, &failed_unit))
        .filter_map(|item| item["key"].as_str())
        .min()
}

/// Write what the Keeper does not hold yet; a group that ended leaves once that is recorded.
pub(super) fn deliver(
    keeper: &mut dyn Incidents,
    groups: &mut Groups,
    host: &str,
) -> Result<(), String> {
    if groups.is_empty() {
        return Ok(());
    }
    let items = keeper
        .items()
        .map_err(|error| format!("keeper items unreadable: {error}"))?;
    let mut failed = Vec::new();
    let mut done = Vec::new();
    for (subject, group) in groups.iter_mut() {
        let opened = format!("Always failing {subject} on {host}:");
        let ended = format!("Always failing ended {subject} on {host}:");
        let current = open_on(&items, &opened, &ended);
        let sent = if let Some(at) = group.ended {
            let at = chrono::DateTime::from_timestamp(at, 0).unwrap_or_default();
            let note = format!(
                "{ended}\nA run of {} on {host} succeeded at {}.",
                group.unit,
                at.to_rfc3339()
            );
            let sent = current.map_or(Ok(()), |key| keeper.incident(key, &note));
            if sent.is_ok() {
                done.push(subject.clone());
            }
            sent
        } else if let Some(key) = current {
            group.item = Some(key.to_owned());
            Ok(())
        } else if let Some(key) = owner(&items, &group.unit, &group.cause) {
            let note = format!(
                "{opened}\n{} on {host} failed every run for 24 h: {} runs, cause: {}.",
                group.unit, group.count, group.cause
            );
            let sent = keeper.incident(key, &note);
            if sent.is_ok() {
                group.item = Some(key.to_owned());
            }
            sent
        } else {
            Ok(())
        };
        failed.extend(sent.err().map(|error| format!("{subject}: {error}")));
    }
    for subject in done {
        groups.remove(&subject);
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join(" | "))
    }
}
