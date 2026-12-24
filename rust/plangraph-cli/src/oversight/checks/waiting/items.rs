//! Rules over the item snapshot: operator inbox, operator steps and idle gate-path work.
use super::{age, signal, steps::step_faults};
use crate::oversight::finding::Signal;
use chrono::DateTime;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const INBOX_WINDOW: i64 = 72 * 3600;
const STALE_STEP: i64 = 86_400;
const IDLE_WORK: i64 = 2 * 3600;

/// The newest time the keeper shows for each item, as seconds since the epoch.
pub(super) type Latest = BTreeMap<String, i64>;

/// Collect evidence, activity and question times; none of these always moves `updated_at`.
pub(super) fn latest_events(items: &[Value], activity: &[Value], questions: &[Value]) -> Latest {
    let evidence = items.iter().flat_map(|item| {
        let rows = item["evidence"].as_array().into_iter().flatten();
        rows.map(move |row| (&item["key"], &row["at"]))
    });
    let activity = activity.iter().map(|row| (&row["key"], &row["ts"]));
    let asked = questions
        .iter()
        .map(|row| (&row["key"], &row["created_at"]));
    let mut latest = Latest::new();
    for (key, stamp) in evidence.chain(activity).chain(asked) {
        if let Some(key) = key.as_str() {
            note(&mut latest, key, stamp);
        }
    }
    latest
}

/// Keep `stamp` when it is the newest time seen for `key`.
pub(super) fn note(latest: &mut Latest, key: &str, stamp: &Value) {
    let at = stamp
        .as_str()
        .and_then(|stamp| DateTime::parse_from_rfc3339(stamp).ok());
    if let Some(at) = at {
        let newest = latest.entry(key.to_owned()).or_insert(at.timestamp());
        *newest = (*newest).max(at.timestamp());
    }
}

/// The item's own stamp: its last update, else its creation.
fn stamp(item: &Value) -> &Value {
    item["updated_at"]
        .as_str()
        .map_or(&item["created_at"], |_| &item["updated_at"])
}

/// Seconds since the newest event or update of an item.
pub(super) fn idle(key: &str, item: &Value, latest: &Latest, now: i64) -> Option<i64> {
    let event = latest.get(key).map(|at| now - at);
    age(stamp(item), now).into_iter().chain(event).min()
}

/// Report operator items left waiting, unsafe or stale operator steps and idle gate-path work.
pub(super) fn signals(rows: &[Value], latest: &Latest, now: i64) -> Vec<Signal> {
    let by_key: BTreeMap<&str, &Value> = rows
        .iter()
        .filter(|item| {
            !matches!(
                item["state"].as_str(),
                Some("done" | "closed" | "cancelled")
            )
        })
        .filter_map(|item| Some((item["key"].as_str()?, item)))
        .collect();
    let mut successors: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (key, item) in &by_key {
        for source in dependencies(item) {
            successors.entry(source).or_default().push(key);
        }
    }
    let mut signals = Vec::new();
    for (&key, item) in &by_key {
        let kind = item["kind"].as_str().unwrap_or("");
        let operator = truthy(&item["operator"]);
        let waited = age(stamp(item), now);
        if (operator || matches!(kind, "question" | "decision" | "operator_task"))
            && waited.is_some_and(|age| age > INBOX_WINDOW)
        {
            let since = stamp(item).as_str().unwrap_or("");
            signals.push(signal(
                "inbox_overdue",
                key,
                &format!("operator item {key} ({kind}) waiting since {since}"),
            ));
        }
        if !operator && kind != "operator_task" {
            continue;
        }
        let text = item["description"].as_str().unwrap_or("");
        for (rule, problem) in step_faults(text) {
            signals.push(signal(rule, key, &format!("operator step {key} {problem}")));
        }
        let stale = idle(key, item, latest, now).is_some_and(|age| age >= STALE_STEP);
        if kind == "operator_task" && stale {
            if let Some((priority_key, owner)) = gated(key, &successors, &by_key) {
                signals.push(signal(
                    "operator_step_stale",
                    key,
                    &format!("operator {key} gates {priority_key} owner {owner}"),
                ));
            }
        }
    }
    signals.extend(critical_idle(rows, &by_key, latest, now));
    signals
}

/// The keys an item waits on.
fn dependencies(item: &Value) -> impl Iterator<Item = &str> {
    item["depends_on"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Report unclaimed items that hold an open gate, have every dependency done and sit idle.
fn critical_idle(
    rows: &[Value],
    open: &BTreeMap<&str, &Value>,
    latest: &Latest,
    now: i64,
) -> Vec<Signal> {
    // The path to a gate runs through finished items too.
    let all: BTreeMap<&str, &Value> = rows
        .iter()
        .filter_map(|item| Some((item["key"].as_str()?, item)))
        .collect();
    let mut todo: Vec<&str> = open
        .iter()
        .filter(|(_, item)| matches!(item["kind"].as_str(), Some("gate" | "goal")))
        .map(|(key, _)| *key)
        .collect();
    let mut on_path = BTreeSet::new();
    while let Some(key) = todo.pop() {
        if on_path.insert(key) {
            todo.extend(all.get(key).into_iter().flat_map(|item| dependencies(item)));
        }
    }
    on_path
        .into_iter()
        .filter_map(|key| Some((key, *open.get(key)?)))
        .filter(|(_, item)| item["state"] != "claimed")
        .filter(|(_, item)| {
            dependencies(item).all(|dep| all.get(dep).is_some_and(|dep| dep["state"] == "done"))
        })
        .filter(|(key, item)| idle(key, item, latest, now).is_some_and(|age| age > IDLE_WORK))
        .map(|(key, item)| {
            let state = item["state"].as_str().unwrap_or("open");
            let text = format!("{state} {key} idle with all dependencies done");
            signal("critical_idle", key, &text)
        })
        .collect()
}

/// Name the highest-priority (9 or more) open item that waits on `key`.
fn gated(
    key: &str,
    successors: &BTreeMap<&str, Vec<&str>>,
    items: &BTreeMap<&str, &Value>,
) -> Option<(String, String)> {
    let mut seen = BTreeSet::from([key]);
    let mut todo = successors.get(key).cloned().unwrap_or_default();
    let mut found: Vec<(i64, &str)> = Vec::new();
    while let Some(next) = todo.pop() {
        if !seen.insert(next) {
            continue;
        }
        let priority = items[next]["priority"].as_i64().unwrap_or(0);
        if priority >= 9 {
            found.push((-priority, next));
        }
        todo.extend(successors.get(next).into_iter().flatten());
    }
    let (_, first) = found.into_iter().min()?;
    let owner = items[first]["owner"].as_str().unwrap_or("unknown");
    Some((first.into(), owner.into()))
}

/// The keeper stores flags as booleans or as 0 and 1.
fn truthy(value: &Value) -> bool {
    value.as_bool() == Some(true) || value.as_i64().is_some_and(|number| number != 0)
}
