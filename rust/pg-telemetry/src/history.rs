//! What moved and what waits: flow history, work in progress and the operator's queue.
//!
//! Each field follows one keeper reference: `store_read._alerts` for leases, reviews, stalls,
//! findings and refusals; `oversight.r3_critical_idle` for idle gate work; `store_needs._needs_you`
//! for the operator's queue. The thresholds are the keeper's defaults.
use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use fancy_regex::Regex;
use serde_json::{json, Map, Value};

use crate::history_graph::ancestors;
use crate::snapshot::{AlertRow, Detail, Snapshot};
use crate::{dependencies_done, query_result, timestamp};

pub(crate) const LEASE_WARN_S: i64 = 15 * 60;
pub(crate) const REVIEW_OVERDUE_S: i64 = 4 * 3600;
pub(crate) const ALERT_WINDOW_S: i64 = 7 * 86400;
pub(crate) const STALL_S: i64 = 2 * 3600;
const REFUSAL_TIMES_CAP: i64 = 256;

/// The newest event time of each key, heartbeats included, compared as the keeper stores it.
fn last_events(snapshot: &Snapshot) -> BTreeMap<&str, &str> {
    let mut last = BTreeMap::new();
    for (key, ts, ..) in &snapshot.events {
        if let Some(key) = key {
            let entry = last.entry(key.as_str()).or_insert(ts.as_str());
            if ts.as_str() > *entry {
                *entry = ts;
            }
        }
    }
    last
}

/// Open work of a project that nothing can move: no ready item, none in flight, a goal open.
fn stalled(snapshot: &Snapshot) -> BTreeMap<&str, bool> {
    let mut projects: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
    for (key, item) in &snapshot.items {
        let (moving, goal_open) = projects.entry(&item.project).or_default();
        *moving |= matches!(item.state.as_str(), "claimed" | "in_review")
            || (item.state == "open" && dependencies_done(key, &snapshot.items, &snapshot.parents));
        *goal_open |= item.kind.as_deref() == Some("goal") && !item.terminal();
    }
    projects
        .into_iter()
        .map(|(project, (moving, goal_open))| (project, !moving && goal_open))
        .collect()
}

/// Ready, unclaimed items on the path to an open gate or goal that had no sign of life.
fn critical_idle(snapshot: &Snapshot) -> (Vec<Value>, usize) {
    let closed = |state: &str| matches!(state, "done" | "closed");
    let gates = snapshot.items.iter().filter(|(_, item)| {
        matches!(item.kind.as_deref(), Some("gate" | "goal")) && !closed(&item.state)
    });
    let on_path = ancestors(gates.map(|(key, _)| key.as_str()), &snapshot.parents);
    let last = last_events(snapshot);
    let (mut rows, mut unknown) = (Vec::new(), 0);
    for (key, item) in &snapshot.items {
        if !on_path.contains(key.as_str())
            || closed(&item.state)
            || item.state == "claimed"
            || !dependencies_done(key, &snapshot.items, &snapshot.parents)
        {
            continue;
        }
        let detail = &snapshot.details[key];
        let stamp = [
            last.get(key.as_str()).copied(),
            detail.updated_at.as_deref(),
            detail.created_at.as_deref(),
        ]
        .into_iter()
        .flatten()
        .find(|stamp| !stamp.is_empty());
        match stamp.and_then(timestamp) {
            None => unknown += 1,
            Some(time) => {
                let age = (snapshot.as_of - time).num_seconds();
                if age > STALL_S {
                    rows.push(json!({
                        "key": key, "state": item.state, "last": stamp, "age_s": age
                    }));
                }
            }
        }
    }
    (rows, unknown)
}

/// The refusal times a row remembers, as epoch seconds; an older row counts `n` at `last_seen`.
fn refusal_times(row: &AlertRow) -> Vec<f64> {
    let listed = row
        .msg
        .as_deref()
        .and_then(|msg| serde_json::from_str::<Vec<Value>>(msg).ok())
        .and_then(|times| times.iter().map(Value::as_f64).collect::<Option<Vec<_>>>());
    listed.unwrap_or_else(|| {
        row.last_seen
            .as_deref()
            .and_then(timestamp)
            .map_or_else(Vec::new, |last| {
                let count = usize::try_from(row.n.min(REFUSAL_TIMES_CAP)).unwrap_or(0);
                vec![last.timestamp() as f64; count]
            })
    })
}

/// Findings and refusals that are wrong now, with counts of what was left out. `since` drops the
/// records last seen before it.
fn alerts(snapshot: &Snapshot, since: Option<DateTime<Utc>>) -> (Map<String, Value>, usize) {
    let cutoff = snapshot.as_of.timestamp_micros() as f64 / 1e6 - ALERT_WINDOW_S as f64;
    let (mut findings, mut refusals) = (Vec::new(), Vec::new());
    let (mut hidden_findings, mut hidden_refusals, mut unknown) = (0, 0, 0);
    for row in &snapshot.alerts {
        let item = row.key.as_ref().map(|key| snapshot.items.get(key));
        if matches!(item, Some(None)) {
            continue;
        }
        let seen = row.last_seen.as_deref().and_then(timestamp);
        match (seen, since) {
            (Some(seen), Some(since)) if seen < since => continue,
            (None, _) => unknown += 1,
            _ => {}
        }
        let state = item.flatten().map_or("open", |item| item.state.as_str());
        let current = row.state == "open"
            && matches!(state, "open" | "claimed" | "in_review")
            && seen.is_none_or(|seen| seen.timestamp_micros() as f64 / 1e6 >= cutoff);
        if row.kind == "finding" {
            if current {
                findings.push(json!({
                    "ts": row.first_seen, "key": row.key, "code": row.code, "msg": row.msg
                }));
            } else {
                hidden_findings += 1;
            }
            continue;
        }
        let recent = refusal_times(row).iter().filter(|t| **t >= cutoff).count();
        if recent < 2 {
            hidden_refusals += usize::from(row.n >= 2);
        } else if current {
            refusals.push((row.key.clone(), recent));
        } else {
            hidden_refusals += 1;
        }
    }
    refusals.sort();
    let refusals: Vec<_> = refusals
        .into_iter()
        .map(|(key, count)| json!({"key": key, "count": count}))
        .collect();
    let value = json!({
        "findings": findings, "refusals": refusals,
        "hidden": {"window_s": ALERT_WINDOW_S, "findings": hidden_findings,
                   "refusal_keys": hidden_refusals},
    });
    (value.as_object().cloned().unwrap_or_default(), unknown)
}

/// Stalled projects, idle gate work and the alert records.
pub(crate) fn flow_history(snapshot: &Snapshot, since: Option<DateTime<Utc>>) -> Value {
    let (mut value, unreadable) = alerts(snapshot, since);
    let (idle, unprovable) = critical_idle(snapshot);
    let stalls = stalled(snapshot);
    let n = stalls.len()
        + idle.len()
        + ["findings", "refusals"]
            .iter()
            .map(|field| value[*field].as_array().map_or(0, Vec::len))
            .sum::<usize>();
    value.insert("stalled".into(), json!(stalls));
    value.insert("stall_s".into(), json!(STALL_S));
    value.insert("critical_idle".into(), json!(idle));
    query_result(
        Value::Object(value),
        n,
        snapshot.unmatched,
        unreadable + unprovable,
    )
}

/// Claimed and in-review items: how close a lease is to its end, how long a review has waited.
pub(crate) fn wip_age(snapshot: &Snapshot) -> Value {
    let (mut rows, mut unknown) = (Vec::new(), 0);
    for (key, item) in &snapshot.items {
        let detail = &snapshot.details[key];
        match item.state.as_str() {
            "claimed" => {
                let due = detail.lease_until.as_deref().and_then(timestamp);
                unknown += usize::from(due.is_none());
                let expiring = due.map(|due| {
                    (due - snapshot.as_of).num_microseconds()
                        <= chrono::Duration::seconds(LEASE_WARN_S).num_microseconds()
                });
                rows.push(json!({
                    "key": key, "state": item.state, "claimed_by": detail.claimed_by,
                    "lease_until": detail.lease_until, "lease_expiring": expiring
                }));
            }
            "in_review" => {
                let since = detail.updated_at.as_deref().and_then(timestamp);
                unknown += usize::from(since.is_none());
                let age = since.map(|since| snapshot.as_of - since);
                rows.push(json!({
                    "key": key, "state": item.state,
                    "review_age_s": age.map(|age| age.num_seconds()),
                    "review_overdue": age.map(|age| {
                        age > chrono::Duration::seconds(REVIEW_OVERDUE_S)
                    })
                }));
            }
            _ => {}
        }
    }
    let n = rows.len();
    query_result(
        json!({"lease_warn_s": LEASE_WARN_S, "review_overdue_s": REVIEW_OVERDUE_S, "items": rows}),
        n,
        snapshot.unmatched,
        unknown,
    )
}

/// The keeper's wait sentence: `store_needs._WAIT`.
fn wait_pattern() -> Result<Regex, String> {
    let token = r"(?<![\w-])(?:operator(?:-\d+)?|OS-\d+(?:-[A-Za-z0-9]+)?)(?![\w-])";
    let negated = r"(?![^\n.;]*\b(?:no|not|without|never)\b[ \t]+(?:\w+[ \t]+){0,2}waiting\b)";
    let unneeded = r"(?![^\n.;]{0,30}\b(?:not|n't)\b[ \t]+(?:be[ \t]+)?(?:required|needed)\b)";
    let article = r"(?:an?[ \t]+|the[ \t]+)?";
    let pattern = [
        r"(?i)(?:^|[\n.;])",
        negated,
        r"[-*>\[\]_~#\d. \t]{0,8}(?:[^\n.;:=]{1,40}[:=][ \t]*)?(?:waiting_on[ \t]*:[ \t]*(?:",
        token,
        r")|IDLE\b(?=[^\n.;]{0,30}",
        token,
        r")[ \t]*(?:(?:until|for|on|from|by)\b[ \t]*|:[ \t]*)?",
        article,
        token,
        r"|[^\n.;]{0,40}?\bwaiting on\b(?=[^\n.;]{0,30}",
        token,
        r")[ \t]*",
        article,
        token,
        ")",
        unneeded,
    ]
    .concat();
    Regex::new(&pattern).map_err(|_| "cannot build the operator wait pattern".into())
}

/// Whether the item's own text says it waits on the operator; a search that gives up is unknown.
fn says_it_waits(pattern: &Regex, detail: &Detail) -> Option<bool> {
    let text = detail
        .text
        .iter()
        .map(|field| field.as_deref().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    pattern.is_match(&text).ok()
}

/// The operator's queue in the keeper's order, then the unlinked waits its text names.
pub(crate) fn operator_starvation(snapshot: &Snapshot) -> Result<Value, String> {
    let pattern = wait_pattern()?;
    let mut waiting_on_key: BTreeMap<&str, usize> = BTreeMap::new();
    for (key, item) in &snapshot.items {
        if !item.terminal() {
            for dep in snapshot.parents.get(key).into_iter().flatten() {
                *waiting_on_key.entry(dep).or_default() += 1;
            }
        }
    }
    let unblocks = |key: &str| waiting_on_key.get(key).copied().unwrap_or(0);
    let row = |key: &str, kind: Option<&str>, wait: Option<&str>, unblocks: usize| {
        let item = &snapshot.items[key];
        json!({
            "key": key, "project": item.project, "kind": kind, "state": item.state,
            "wait": wait, "priority": item.priority, "unblocks": unblocks
        })
    };
    let mut genuine: Vec<_> = snapshot
        .items
        .iter()
        .filter(|(_, item)| !item.terminal() && !item.agent())
        .collect();
    genuine.sort_by(|a, b| {
        unblocks(b.0)
            .cmp(&unblocks(a.0))
            .then_with(|| b.1.priority.cmp(&a.1.priority))
            .then_with(|| a.0.cmp(b.0))
    });
    let named: BTreeSet<&str> = genuine
        .iter()
        .filter(|(_, item)| item.kind.as_deref() != Some("operator_wait_unlinked"))
        .map(|(key, _)| key.as_str())
        .collect();
    let mut rows: Vec<_> = genuine
        .iter()
        .map(|(key, item)| {
            let wait = snapshot.details[*key].wait.as_deref();
            row(key, item.kind.as_deref(), wait, unblocks(key))
        })
        .collect();
    let mut unknown = 0;
    for (key, item) in &snapshot.items {
        if !matches!(item.state.as_str(), "claimed" | "in_review") || named.contains(key.as_str()) {
            continue;
        }
        match says_it_waits(&pattern, &snapshot.details[key]) {
            None => unknown += 1,
            Some(false) => {}
            Some(true) => {
                let linked = snapshot.parents.get(key).into_iter().flatten().any(|dep| {
                    snapshot
                        .items
                        .get(dep)
                        .is_some_and(|dep| dep.operator && dep.state == "open")
                });
                if !linked {
                    rows.push(row(key, Some("operator_wait_unlinked"), Some("task"), 0));
                }
            }
        }
    }
    let n = rows.len();
    Ok(query_result(json!(rows), n, snapshot.unmatched, unknown))
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
