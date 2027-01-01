//! One incident per group on the item that owns it, and one note when the group ends.
use super::{grouping, reason, tracks, Group, Groups, Incidents, Run};
use crate::ci_watch::keeper;
use crate::feeder::{SlowKeeper, Transport};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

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

fn live(item: &Value) -> bool {
    !matches!(item["state"].as_str(), Some("done" | "cancelled"))
}

/// The first lines of an item's incidents, oldest first.
fn lines(item: &Value) -> impl DoubleEndedIterator<Item = &str> {
    item["incidents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|incident| incident["text"].as_str()?.lines().next())
}

/// The first lines of a group's opening and end notes.
fn markers(subject: &str, host: &str) -> (String, String) {
    (
        format!("Always failing {subject} on {host}:"),
        format!("Always failing ended {subject} on {host}:"),
    )
}

/// The open item whose history holds the group's incident with no end note after it; an item
/// that is done or cancelled takes no more notes.
fn open_on<'a>(items: &'a [Value], opened: &str, ended: &str) -> Option<&'a str> {
    items.iter().filter(|item| live(item)).find_map(|item| {
        let last = lines(item)
            .rev()
            .find(|line| *line == opened || *line == ended)?;
        item["key"].as_str().filter(|_| last == opened)
    })
}

/// The recorded reasons of the runs that a group counts.
fn recorded<'a>(runs: &'a [Run], group: &Group) -> BTreeSet<&'a str> {
    let key = Some(grouping(&group.cause));
    runs.iter()
        .filter(|run| run.unit == group.unit && run.failed.as_deref().map(grouping) == key)
        .filter_map(|run| run.declared.as_deref())
        .collect()
}

/// The open item that declares the cause, a recorded reason or the failed unit, by the friction
/// signature.
fn owner<'a>(
    items: &'a [Value],
    unit: &str,
    cause: &str,
    recorded: &BTreeSet<&str>,
) -> Option<&'a str> {
    let failed_unit = reason(&format!("failed systemd unit {unit}"));
    items
        .iter()
        .filter(|item| live(item))
        .filter(|item| {
            let mut names = recorded
                .iter()
                .copied()
                .chain([cause, failed_unit.as_str()]);
            names.any(|name| tracks(item, name))
        })
        .filter_map(|item| item["key"].as_str())
        .min()
}

fn end_note(ended: &str, unit: &str, host: &str, at: i64) -> String {
    let at = chrono::DateTime::from_timestamp(at, 0).unwrap_or_default();
    format!(
        "{ended}\nA run of {unit} on {host} succeeded at {}.",
        at.to_rfc3339()
    )
}

/// Write the group's opening on its owner, unless the Keeper holds it or nobody owns it.
fn open<'a>(
    keeper: &mut dyn Incidents,
    items: &'a [Value],
    group: &mut Group,
    runs: &[Run],
    opened: &str,
    current: Option<&'a str>,
    host: &str,
) -> Result<Option<&'a str>, String> {
    let key = match current {
        Some(key) => key,
        None => {
            let declared = recorded(runs, group);
            let Some(key) = owner(items, &group.unit, &group.cause, &declared) else {
                return Ok(None);
            };
            let note = format!(
                "{opened}\n{} on {host} failed every run for 24 h; {} runs with cause: {}.",
                group.unit, group.count, group.cause
            );
            keeper.incident(key, &note)?;
            key
        }
    };
    group.item = Some(key.to_owned());
    Ok(Some(key))
}

/// End each incident that the Keeper holds without a group here, once its unit succeeds: the
/// runner may have ended between the write and its checkpoint.
fn end_unknown(
    keeper: &mut dyn Incidents,
    items: &[Value],
    groups: &Groups,
    host: &str,
    succeeded: &dyn Fn(&str) -> Option<i64>,
    failed: &mut Vec<String>,
) {
    let suffix = format!(" on {host}:");
    let subjects: BTreeSet<&str> = items
        .iter()
        .flat_map(lines)
        .filter_map(|line| line.strip_prefix("Always failing ")?.strip_suffix(&suffix))
        .filter(|subject| !subject.starts_with("ended ") && !groups.contains_key(*subject))
        .collect();
    for subject in subjects {
        let (opened, ended) = markers(subject, host);
        let Some((unit, _)) = subject.rsplit_once(':') else {
            continue;
        };
        let (Some(key), Some(at)) = (open_on(items, &opened, &ended), succeeded(unit)) else {
            continue;
        };
        let sent = keeper.incident(key, &end_note(&ended, unit, host, at));
        failed.extend(sent.err().map(|error| format!("{subject}: {error}")));
    }
}

pub(super) struct Delivery {
    pub(super) active: BTreeMap<String, Option<String>>,
    pub(super) failures: Vec<String>,
}

/// Return ownership from the lookup and confirmed writes that drive the lifecycle.
pub(super) fn deliver(
    keeper: &mut dyn Incidents,
    groups: &mut Groups,
    runs: &[Run],
    host: &str,
    succeeded: &dyn Fn(&str) -> Option<i64>,
) -> Result<Delivery, String> {
    let items = keeper
        .items()
        .map_err(|error| format!("keeper items unreadable: {error}"))?;
    let mut failed = Vec::new();
    let mut active = BTreeMap::new();
    end_unknown(keeper, &items, groups, host, succeeded, &mut failed);
    let mut done = Vec::new();
    for (subject, group) in groups.iter_mut() {
        let (opened, ended) = markers(subject, host);
        let current = open_on(&items, &opened, &ended);
        let sent = match group.ended {
            // An opening that never reached the Keeper is written before its end.
            Some(at) => match (current, group.item.is_none()) {
                (None, false) => Ok(None),
                _ => open(keeper, &items, group, runs, &opened, current, host),
            }
            .and_then(|key| {
                if let Some(key) = key {
                    keeper.incident(key, &end_note(&ended, &group.unit, host, at))?;
                }
                done.push(subject.clone());
                Ok(())
            }),
            None => open(keeper, &items, group, runs, &opened, current, host).map(|item| {
                active.insert(subject.clone(), item.map(str::to_owned));
            }),
        };
        failed.extend(sent.err().map(|error| format!("{subject}: {error}")));
    }
    for subject in done {
        groups.remove(&subject);
    }
    Ok(Delivery {
        active,
        failures: failed,
    })
}
