//! Alarm when a whole Plan-Item has long been on main and its key is still not done.
use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::PathBuf};

pub(super) const ID: &str = "merge.open-overdue";

/// The watcher writes every hour; after three missed hours its list no longer counts.
const STALE: i64 = 3 * 3600;

/// One key the watcher saw on main, with the time and request that brought it there.
struct Merged {
    key: String,
    pr: Option<u64>,
    at: i64,
}

/// What the batch of reconcile-merged says, and why it cannot be taken as complete.
struct Batch {
    merged: Vec<Merged>,
    gap: Option<String>,
}

/// Compare the batch of reconcile-merged with the keeper's present states.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let mut batch = batch(ctx).unwrap_or_else(|reason| Batch {
        merged: Vec::new(),
        gap: Some(reason),
    });
    batch
        .merged
        .retain(|row| ctx.now - row.at >= ctx.check.limit);
    // The keeper is asked also with nothing overdue, so its outage is never silence.
    let states = match states(ctx) {
        Ok(states) => states,
        Err(reason) => {
            let reason = match batch.gap {
                Some(gap) => format!("{gap}; {reason}"),
                None => reason,
            };
            return Ok(observed(Vec::new(), Some(reason)));
        }
    };
    let mut signals = Vec::new();
    let mut gap = batch.gap;
    for row in batch.merged {
        match states.get(&row.key).map(String::as_str) {
            Some(state @ ("open" | "claimed" | "in_review")) => {
                signals.push(signal(&row, state, ctx.now))
            }
            Some(_) => {}
            None => gap = Some(format!("the keeper does not list {}", row.key)),
        }
    }
    Ok(observed(signals, gap))
}

/// A gap is reported as unreadable, so no open alarm clears and silence is never claimed.
fn observed(signals: Vec<Signal>, gap: Option<String>) -> Observation {
    Observation {
        signals,
        data: Value::Null,
        complete: gap.is_none(),
        blind: gap.map(|reason| format!("unreadable: {reason}")),
    }
}

/// Read the file the hourly reconcile-merged unit leaves; no git is read here.
fn batch(ctx: &Context<'_>) -> Result<Batch, String> {
    let path = ctx
        .probe
        .setting("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.home.join(".local/state"))
        .join("pg-reconcile-merged/watch.json");
    // Content and time come from one open handle, so a replacement cannot mix them.
    let read = ctx.probe.file_chunk(&path, None, 0);
    let read = read.map_err(|error| format!("cannot read watch.json: {error}"))?;
    let read = read.ok_or("reconcile-merged has written no watch.json")?;
    if read.bytes.len() as u64 != read.meta.len {
        return Err("watch.json of reconcile-merged exceeds the read limit".into());
    }
    // An expired list may name a landing that was since reverted: none of its rows count.
    if ctx.now - read.meta.modified > STALE {
        return Err("watch.json of reconcile-merged is more than 3 h old".into());
    }
    let file: Value = serde_json::from_slice(&read.bytes)
        .map_err(|_| "watch.json of reconcile-merged is not JSON")?;
    let rows = file["merged_open"]
        .as_array()
        .ok_or("watch.json has no merged_open list")?;
    let merged = rows.iter().map(merged).collect::<Option<Vec<_>>>();
    let merged = merged.ok_or("watch.json has a row without key or merge time")?;
    let unread: Vec<&str> = file["merged_open_unread"]
        .as_array()
        .ok_or("watch.json has no merged_open_unread list")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let gap =
        (!unread.is_empty()).then(|| format!("no merge evidence read for {}", unread.join(", ")));
    Ok(Batch { merged, gap })
}

fn merged(row: &Value) -> Option<Merged> {
    let at = chrono::DateTime::parse_from_rfc3339(row["merged_at"].as_str()?).ok()?;
    Some(Merged {
        key: row["key"].as_str()?.into(),
        pr: row["pr"].as_u64(),
        at: at.timestamp(),
    })
}

/// The present state of every key, so a close made after the batch raises nothing.
fn states(ctx: &Context<'_>) -> Result<BTreeMap<String, String>, String> {
    let body = ctx.probe.http_get("v1/snapshot?fmt=json", true)?;
    let snapshot: Value =
        serde_json::from_slice(&body).map_err(|_| "invalid keeper snapshot".to_owned())?;
    let items = snapshot["items"]
        .as_array()
        .ok_or("keeper snapshot has no items")?;
    Ok(items
        .iter()
        .filter_map(|item| Some((item["key"].as_str()?.into(), item["state"].as_str()?.into())))
        .collect())
}

/// Word one overdue key as a line a person can act on.
fn signal(row: &Merged, state: &str, now: i64) -> Signal {
    let age = now - row.at;
    let through = row.pr.map_or_else(
        || "a commit with no known pull request number".into(),
        |pr| format!("pull request #{pr}"),
    );
    let mut signal = Signal::new(
        &row.key,
        Severity::Warn,
        &format!(
            "{} is still {state} although {through} has been on main for {} h {:02} min",
            row.key,
            age / 3600,
            age % 3600 / 60
        ),
    );
    signal.evidence = json!({"key": row.key, "pr": row.pr, "state": state, "age_seconds": age});
    signal
}
