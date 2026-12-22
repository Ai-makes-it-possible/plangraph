//! Keeper work that waits: alarms, questions, projector progress, burn, idle work and lanes.
use super::repo::checkout;
use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use chrono::DateTime;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

mod confirm;
mod items;
mod lanes;
mod steps;

pub(super) const ID: &str = "keeper.waiting";
const ALARMS: &str = "v1/alarms";
const QUESTIONS: &str = "v1/questions?state=open";
const SNAPSHOT: &str = "v1/snapshot?fmt=json&fields=kind,state,operator,priority,description,depends_on,owner,updated_at,created_at,evidence&blocks=items,activity";
const WATERMARK: &str = "v1/projector_watermark";
const WATERMARK_STALE: i64 = 1800;
const BURN_LIMIT: f64 = 1.0;
const READ_LIMIT: Duration = Duration::from_secs(8);

/// Read the keeper views beside each other; a failed view keeps its earlier findings open.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let began = Instant::now();
    let day = DateTime::from_timestamp(ctx.now, 0)
        .ok_or("invalid clock")?
        .format("%Y-%m-%d");
    let burn_path = format!("v1/metrics?day={day}&metric=claude_burn_index");
    let repo = checkout(ctx);
    // One after another the reads could outlast the runner's deadline and lose every finding.
    let (views, open, judged) = std::thread::scope(|scope| {
        let panicked = |_| Err("keeper read panicked".to_owned());
        let others = [ALARMS, WATERMARK, burn_path.as_str()]
            .map(|path| scope.spawn(move || read(ctx, path)));
        let lanes = scope.spawn(|| lanes::ahead(ctx.probe, &repo, ctx.now));
        let questions = scope.spawn(|| read(ctx, QUESTIONS));
        let snapshot = read(ctx, SNAPSHOT);
        let open = questions.join().unwrap_or_else(panicked);
        let open = open.and_then(|view| list(&view, "questions").cloned());
        let scanned = move || {
            let scanned = lanes.join();
            scanned.unwrap_or_else(|_| Err("lane scan panicked".into()))
        };
        let judged = confirm::judge(ctx, snapshot, &open, scanned, began);
        let views = others.map(|view| view.join().unwrap_or_else(panicked));
        (views, open, judged)
    });
    let [alarm_view, watermark, burn_view] = views;
    // Alarms and overdue questions go first: the inbox takes only so many new findings a run.
    let (found, unjudged, log) = judged;
    let (mut signals, mut failed) = (Vec::new(), Vec::new());
    let mut take = |name: &str, found: Result<Vec<Signal>, String>| match found {
        Ok(found) => signals.extend(found),
        Err(error) => failed.push(format!("{name}: {error}")),
    };
    let watermark = watermark.and_then(|view| projector(&view));
    let watermark_read = watermark.is_ok();
    take(
        "alarms",
        alarm_view.and_then(|view| Ok(alarms(list(&view, "alarms")?, watermark_read))),
    );
    take("questions", open.map(|rows| questions(&rows, ctx.now)));
    take("watermark", watermark);
    take(
        "metrics",
        burn_view.and_then(|view| Ok(burn(list(&view, "rows")?, &day.to_string()))),
    );
    signals.extend(found);
    failed.extend(unjudged);
    let blind = (!failed.is_empty()).then(|| failed.join("; "));
    Ok(Observation {
        signals,
        data: if log.is_empty() {
            Value::Null
        } else {
            json!({ "not_checked": log })
        },
        complete: blind.is_none(),
        blind,
    })
}

/// Count what was not checked and name the first two, cut so that the line stays inside the
/// runner's 150 characters; every name goes to `log`, under the plural of `kind`.
fn unchecked(kind: &str, why: &str, names: &[String], log: &mut Map<String, Value>) -> String {
    log.insert(format!("{kind}s"), json!(names));
    let first: Vec<String> = names
        .iter()
        .take(2)
        .map(|name| name.chars().take(40).collect())
        .collect();
    let plural = if names.len() == 1 { "" } else { "s" };
    let more = if names.len() > 2 { ", ..." } else { "" };
    let first = first.join(", ");
    format!(
        "{} {kind}{plural} not checked{why}: {first}{more}",
        names.len()
    )
}

/// Read one authenticated keeper view and refuse an error answer.
fn read(ctx: &Context<'_>, path: &str) -> Result<Value, String> {
    let body = ctx.probe.keeper_view(path, READ_LIMIT)?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| "invalid keeper answer")?;
    match value["error"].as_str() {
        Some(error) => Err(error.into()),
        None => Ok(value),
    }
}

/// The named list of a view; its absence is a partial answer.
fn list<'a>(view: &'a Value, field: &str) -> Result<&'a Vec<Value>, String> {
    view[field]
        .as_array()
        .ok_or_else(|| format!("keeper answer has no {field}"))
}

/// Carry one keeper condition under a stable `kind:identity` subject.
fn signal(kind: &str, identity: &str, text: &str) -> Signal {
    let mut signal = Signal::new(&format!("{kind}:{identity}"), Severity::Warn, text);
    signal.evidence = json!({"kind": kind, "key": identity});
    signal
}

/// Forward stalled, merged-open and projector alarms. The retired digest's rows are skipped. A
/// stored watermark alarm stands in only while the watermark itself cannot be read.
fn alarms(rows: &[Value], watermark_read: bool) -> Vec<Signal> {
    rows.iter()
        .filter(|row| !(watermark_read && row["kind"] == "watermark_stale"))
        .filter(|row| {
            !row["workflow_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("oversight"))
        })
        .map(|row| {
            let kind = row["kind"].as_str().unwrap_or("alarm");
            let key = row["key"].as_str().unwrap_or("");
            let detail = row["detail"].as_str().unwrap_or("");
            let identity = match row["workflow_id"].as_str() {
                // The same condition as the direct reading, so the same finding.
                _ if kind == "watermark_stale" => "global".to_owned(),
                Some(workflow) => format!("{key}:{workflow}"),
                None => key.to_owned(),
            };
            signal(kind, &identity, &format!("{kind} {key}: {detail}"))
        })
        .collect()
}

/// Report open questions whose deadline is past; an item can hold several.
fn questions(rows: &[Value], now: i64) -> Vec<Signal> {
    rows.iter()
        .filter(|row| age(&row["deadline"], now).is_some_and(|age| age > 0))
        .map(|row| {
            let key = row["key"].as_str().unwrap_or("");
            let id = &row["id"];
            let deadline = row["deadline"].as_str().unwrap_or("");
            signal(
                "question_overdue",
                &format!("{key}:{id}"),
                &format!("question {id} on {key} is open past its deadline {deadline}"),
            )
        })
        .collect()
}

/// Report a projector whose full scan stopped, although its service may still be active.
fn projector(view: &Value) -> Result<Vec<Signal>, String> {
    let global = view.get("global").ok_or("keeper answer has no global")?;
    let text = if global.is_null() {
        "no global projector watermark".to_owned()
    } else if global["age_s"]
        .as_i64()
        .is_none_or(|age| age > WATERMARK_STALE)
    {
        let last = global["updated_at"].as_str().unwrap_or("unknown");
        format!("global watermark is stale (limit {WATERMARK_STALE}s; last {last})")
    } else {
        return Ok(Vec::new());
    };
    Ok(vec![signal("watermark_stale", "global", &text)])
}

/// Report today's burn index above the gate.
fn burn(rows: &[Value], day: &str) -> Vec<Signal> {
    rows.iter()
        .filter_map(|row| {
            let value = &row["value"];
            value
                .as_f64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .filter(|value| value.is_finite() && *value > BURN_LIMIT)
        .map(|value| {
            let text = format!("burn index {value} on {day} exceeds limit {BURN_LIMIT}");
            signal("burn_over", day, &text)
        })
        .collect()
}

/// Whole seconds since an RFC 3339 stamp; `None` when it is absent or unreadable.
fn age(stamp: &Value, now: i64) -> Option<i64> {
    DateTime::parse_from_rfc3339(stamp.as_str()?)
        .ok()
        .map(|at| now - at.timestamp())
}

#[cfg(test)]
#[path = "waiting_tests.rs"]
mod tests;
