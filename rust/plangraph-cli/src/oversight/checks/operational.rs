//! Landing and writer health signals from the forge, keeper and native run records.
use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use chrono::DateTime;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[path = "operational_sources.rs"]
pub(super) mod sources;

pub(super) const TRAIN_AGE: &str = "landing.train-age";
pub(super) const HAND_CUT: &str = "landing.train-provenance";
pub(super) const WRITER_EARLY: &str = "writer.early-end";
pub(super) const REVIEW_HOLD: &str = "writer.review-hold";
pub(super) const CI_PRESSURE: &str = "landing.ci-per-item";
pub(super) const CLOSE_AGE: &str = "keeper.close-age";

const HOUR: i64 = 3600;

struct Train {
    number: u64,
    head: String,
    landed: Option<i64>,
}

/// Sample only the source needed for the check, independently of the health of other sources.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let limit = ctx.check.limit;
    let now = ctx.now;
    let since = ctx.prior["observed_since"].as_i64().unwrap_or(now);
    let mut data = json!({"observed_since": since});
    let mut blind = None;
    let signals = match ctx.check.id.as_str() {
        TRAIN_AGE | HAND_CUT => {
            let (source, repo) = sources::forge(ctx)?;
            let built = crate::land::delivery::heads(&repo)?.into_keys().collect();
            let slug = source.repo.clone();
            let trains = sources::trains(source, now, limit)?;
            if ctx.check.id == HAND_CUT {
                hand_cut(&trains, &built)
            } else {
                let (ready, coverage) = sources::ready(ctx, &repo, &slug)?;
                blind = coverage;
                train_age(&trains, &built, &ready, now, limit, since)
            }
        }
        WRITER_EARLY | REVIEW_HOLD => {
            let (rows, coverage) = sources::runs(ctx)?;
            blind = coverage;
            if ctx.check.id == WRITER_EARLY {
                early_writers(&rows, now, limit)
            } else {
                review_holds(&rows, now, limit)
            }
        }
        CI_PRESSURE => {
            let (mut source, _) = sources::forge(ctx)?;
            let (window, items) =
                crate::throughput::items_landed(ctx.home, ctx.env, &source.repo, now)?;
            let attempts = sources::main_attempts(&mut source, window.clone())?;
            data = json!({"window_start": window.start, "window_end": window.end, "merged_items": items.len()});
            ci_pressure(&attempts, &items, limit)
        }
        CLOSE_AGE => {
            let body = ctx.probe.http_get("v1/snapshot?fmt=json", true)?;
            let snapshot: Value =
                serde_json::from_slice(&body).map_err(|_| "invalid keeper snapshot")?;
            let items = snapshot["items"]
                .as_array()
                .ok_or("keeper snapshot has no items")?;
            let (signals, values) = closures(items, "plangraph", now, limit, since);
            data = values;
            signals
        }
        _ => return Err("unknown operational health check".into()),
    };
    Ok(Observation {
        signals,
        data,
        complete: blind.is_none(),
        blind,
    })
}

/// Report a threshold crossing with evidence suitable for the fleet inbox.
fn signal(subject: &str, text: &str, evidence: Value) -> Signal {
    let mut signal = Signal::new(subject, Severity::Urgent, text);
    signal.evidence = evidence;
    signal
}

/// Match each PR to the archived exact head produced by the train builder.
fn hand_cut(trains: &[Train], built: &BTreeSet<String>) -> Vec<Signal> {
    trains
        .iter()
        .filter(|train| !built.contains(&train.head))
        .map(|train| {
            signal(
                &train.number.to_string(),
                &format!(
                    "train PR #{} has no land-train receipt for {}",
                    train.number, train.head
                ),
                json!({"pr": train.number, "head":train.head}),
            )
        })
        .collect()
}

/// Alert on ready work after the most recent proved train landing or the first observation.
fn train_age(
    trains: &[Train],
    built: &BTreeSet<String>,
    ready: &[u64],
    now: i64,
    limit: i64,
    since: i64,
) -> Vec<Signal> {
    let last = trains
        .iter()
        .filter(|train| built.contains(&train.head))
        .filter_map(|train| Some((train.landed?, train.number)))
        .max();
    let age = now.saturating_sub(last.map_or(since, |(at, _)| at));
    if ready.is_empty() || age <= limit {
        return Vec::new();
    }
    vec![signal(
        "ready",
        &format!("no code-built train landed for {age}s; ready PRs {ready:?}"),
        json!({"age_seconds":age, "last_train_pr":last.map(|(_, pr)| pr), "ready_prs":ready}),
    )]
}

/// Read existing Unix-second run timestamps, including fractional timestamps.
fn seconds(value: &Value) -> Option<i64> {
    value
        .as_f64()
        .filter(|n| *n > 0.0 && n.is_finite())
        .map(|n| n as i64)
}

/// Count unsuccessful native writers that ended in the last hour with fewer than two turns.
fn early_writers(rows: &[Value], now: i64, limit: i64) -> Vec<Signal> {
    let mut counts = BTreeMap::<&str, BTreeSet<&str>>::new();
    for row in rows {
        if row["run_kind"] != "native-codex"
            || row["role"] != "implement"
            || row["status"] == "completed"
            || !seconds(&row["ended"]).is_some_and(|at| (now - HOUR..=now).contains(&at))
            || row["writer_turns"]
                .as_array()
                .is_some_and(|turns| turns.len() >= 2)
        {
            continue;
        }
        if let Some(id) = row["run_id"].as_str() {
            let reason = row["reason"]
                .as_str()
                .and_then(|reason| {
                    let prefix = reason.split([':', ' ']).next()?;
                    (prefix.contains('_')
                        && prefix.bytes().all(|c| c.is_ascii_lowercase() || c == b'_'))
                    .then_some(prefix)
                })
                .unwrap_or("unspecified");
            counts.entry(reason).or_default().insert(id);
        }
    }
    counts
        .into_iter()
        .filter(|(_, runs)| runs.len() as i64 >= limit)
        .map(|(reason, runs)| {
            let ids: Vec<_> = runs.into_iter().collect();
            signal(
                reason,
                &format!(
                    "{} native writers ended before turn 2 ({reason}): {}",
                    ids.len(),
                    ids.join(", ")
                ),
                json!({"reason":reason, "runs":ids}),
            )
        })
        .collect()
}

/// An in-flight review stays held until the wait ends or its run record becomes terminal.
fn review_holds(rows: &[Value], now: i64, limit: i64) -> Vec<Signal> {
    rows.iter()
        .filter_map(|row| {
            if !matches!(row["status"].as_str(), Some("running" | "waiting")) {
                return None;
            }
            let id = row["run_id"].as_str()?;
            let (start, deadline) = match row["role"].as_str() {
                Some("review") => (seconds(&row["started"]), seconds(&row["expected_end"])),
                Some("implement") => (
                    seconds(&row["review_wait_started"]).or_else(|| {
                        if row["status"] == "waiting" {
                            seconds(&row["started"])
                        } else {
                            None
                        }
                    }),
                    seconds(&row["review_deadline_unix"]),
                ),
                _ => return None,
            };
            review_hold(id, start?, deadline, now, limit)
        })
        .collect()
}

/// Report an overdue review or writer wait using its deadline if available.
fn review_hold(
    id: &str,
    start: i64,
    deadline: Option<i64>,
    now: i64,
    limit: i64,
) -> Option<Signal> {
    let deadline = deadline.unwrap_or_else(|| start.saturating_add(limit));
    (now > deadline).then(|| {
        signal(
            id,
            &format!(
                "review {id} is {}s past its deadline",
                now.saturating_sub(deadline)
            ),
            json!({"run":id, "started":start, "deadline":deadline}),
        )
    })
}

/// Compare distinct main push CI runs with distinct merged items, retaining rerun counts.
fn ci_pressure(attempts: &[(u64, u64)], items: &[String], limit: i64) -> Vec<Signal> {
    if attempts.len() <= items.len().saturating_mul(limit.max(0) as usize) {
        return Vec::new();
    }
    let runs: Vec<_> = attempts.iter().map(|(id, _)| id).collect();
    let total: u64 = attempts.iter().map(|(_, count)| count).sum();
    vec![signal(
        "main",
        &format!(
            "main CI ran {} workflows for {} merged items in 24h; runs {runs:?}",
            runs.len(),
            items.len()
        ),
        json!({"attempts":total, "runs":runs, "merged_items":items}),
    )]
}

/// Parse a forge or keeper timestamp without falling back to the host's wall clock.
fn timestamp(value: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|at| at.timestamp())
}

/// Include the hourly close count even when there is no stalled priority work.
fn closures(
    items: &[Value],
    project: &str,
    now: i64,
    limit: i64,
    since: i64,
) -> (Vec<Signal>, Value) {
    let mut closed = BTreeMap::new();
    let mut open = BTreeSet::new();
    for item in items {
        let Some(key) = item["key"]
            .as_str()
            .filter(|key| key.split_once(':').is_some_and(|(p, _)| p == project))
        else {
            continue;
        };
        if item["state"] == "done" {
            if let Some(at) = timestamp(&item["done_at"]).filter(|&at| at <= now) {
                closed.insert(key, at);
            }
        } else if item["priority"]
            .as_i64()
            .is_some_and(|priority| priority >= 10)
            && matches!(
                item["state"].as_str(),
                Some("open" | "claimed" | "in_review")
            )
        {
            open.insert(key);
        }
    }
    let last = closed.values().copied().max();
    let age = now.saturating_sub(last.unwrap_or(since));
    let recent = closed.values().filter(|&&time| time > now - HOUR).count();
    let data = json!({"observed_since":since, "last_close":last, "close_age_seconds":age, "closed_last_hour":recent});
    let alarms = if age > limit && !open.is_empty() {
        let keys: Vec<_> = open.into_iter().collect();
        vec![signal(
            "priority-10",
            &format!(
                "no item closed for {age}s while priority-10 items were open: {}",
                keys.join(", ")
            ),
            json!({"age_seconds":age, "open_items":keys, "closed_last_hour":recent}),
        )]
    } else {
        Vec::new()
    };
    (alarms, data)
}

#[cfg(test)]
#[path = "operational_tests.rs"]
mod tests;
