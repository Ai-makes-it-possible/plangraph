//! The refusal records of the spawner, its routes and the feeder.
use super::super::{feeder as feeder_check, friction, operational::sources};
use super::{Context, Run, DAY, LOOKBACK};
use pg_worker_core::hosts::HostRegistry;
use pg_worker_core::run::lifecycle;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

const FEEDER: &str = ".local/state/plangraph/feeder/events.jsonl";
/// Room for the whole journal window of a feeder that ticks every other minute.
const READ_CAP: u64 = 32 * 1024 * 1024;
/// Records are kept by their writers, so a streak of rare runs is proven from a week of them.
const RECORD_LOOKBACK: i64 = 7 * DAY;

/// The failure that a structured line reports, whatever its exit status was.
pub(in crate::oversight::checks) fn reported(row: &Value) -> Option<String> {
    if row["dry_run"] == true {
        return None;
    }
    let why = || row["reason"].as_str().unwrap_or("unspecified failure");
    if let Some(error) = row["error"].as_str().filter(|error| !error.is_empty()) {
        return Some(error.to_owned());
    }
    if row["error"] == true {
        return Some(why().to_owned());
    }
    if row["decision"] == "refused" {
        return blocker(row);
    }
    if matches!(row["status"].as_str(), Some("refused" | "failed")) {
        return Some(why().to_owned());
    }
    (row["alarm"] == true && row["freed_bytes"] == 0).then(|| "alarm without effect".into())
}

/// The reason of a refusal that is more than the feeder's own limits doing their work.
fn blocker(row: &Value) -> Option<String> {
    let listed = row["refusals"].as_array().into_iter().flatten();
    let first = row["reason"].as_str().filter(|reason| !reason.is_empty());
    let mut all: BTreeSet<&str> = listed.filter_map(Value::as_str).collect();
    all.extend(first);
    if all.is_empty() {
        return Some("unspecified failure".into());
    }
    let routine = feeder_check::routine_codes(row, &all).unwrap_or_default();
    let other = first
        .filter(|reason| !routine.contains(reason))
        .or_else(|| all.difference(&routine).next().copied());
    other.map(str::to_owned)
}

/// This host's run records; a host that never ran the spawner has none, which is not a gap.
pub(in crate::oversight::checks) fn run_records(
    ctx: &Context<'_>,
) -> Result<(Vec<Value>, Option<String>), String> {
    let state = sources::spawn_state(ctx, Some("PLANGRAPH_STATE_DIR"));
    if matches!(state.join("runs").try_exists(), Ok(false)) {
        return Ok((Vec::new(), None));
    }
    let (mut rows, gap) = sources::runs(ctx)?;
    retain_local(ctx, &mut rows);
    Ok((rows, gap))
}

/// This host's outcomes since `cutoff`: a resumed run keeps its earlier ones only here.
pub(in crate::oversight::checks) fn published_runs(
    ctx: &Context<'_>,
    cutoff: i64,
) -> Result<Vec<Value>, String> {
    let state = sources::spawn_state(ctx, Some("PLANGRAPH_STATE_DIR"));
    let mut rows = lifecycle::published_since(&state, cutoff)
        .map_err(|error| format!("run lifecycle journal unreadable: {error}"))?;
    retain_local(ctx, &mut rows);
    Ok(rows)
}

/// A record that another host wrote says nothing about this host.
fn retain_local(ctx: &Context<'_>, rows: &mut Vec<Value>) {
    let registry = crate::paths::config_from_env(ctx.home, ctx.env).join("hosts.json");
    let registry = HostRegistry::load(&registry).ok();
    rows.retain(|row| {
        row["host"].as_str().is_none_or(|host| {
            host == ctx.host
                || host == "local"
                || registry.as_ref().is_some_and(|hosts| {
                    hosts
                        .resolve(host)
                        .is_some_and(|entry| entry.id == hosts.self_host().id)
                })
        })
    });
}

/// Whether a record that was written in the window cannot be read.
fn unread_since(root: &Path, cutoff: i64) -> bool {
    let Ok(dirs) = std::fs::read_dir(root) else {
        return true;
    };
    dirs.flatten().any(|dir| {
        let path = dir.path().join("record.json");
        let Ok(meta) = std::fs::metadata(&path) else {
            return false;
        };
        let written = meta.modified().ok();
        let written = written.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
        written.is_none_or(|at| at.as_secs() as i64 > cutoff)
            && std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .is_none_or(|row| !row.is_object())
    })
}

/// How one leg attempt or one whole run ended: a failure with its reason, a success, or neither.
fn outcome<'a>(row: &'a Value, reason: Option<&'a str>) -> Option<Option<&'a str>> {
    match friction::failed_run(row) {
        Some(true) => Some(Some(reason.unwrap_or("unspecified failure"))),
        _ if row["status"] == "completed" => Some(None),
        _ => None,
    }
}

/// One run per spawner record for its role, and one for each leg it tried. The last value says
/// that records of the window are missing from the read.
pub(super) fn spawner(ctx: &Context<'_>) -> (Vec<Run>, Option<String>, bool) {
    let (rows, mut gap) = match run_records(ctx) {
        Ok(read) => read,
        Err(error) => return (Vec::new(), Some(error), true),
    };
    let root = sources::spawn_state(ctx, Some("PLANGRAPH_STATE_DIR")).join("runs");
    let unread = gap.is_some() && unread_since(&root, ctx.now - LOOKBACK);
    let mut runs = Vec::new();
    let mut undated = 0;
    for row in rows.iter().filter(|row| row["dry_run"] != true) {
        let attempts = row["attempts"].as_array().filter(|rows| !rows.is_empty());
        let cause = outcome(row, friction::recorded_reason(row));
        if cause.is_none() && attempts.is_none() {
            continue;
        }
        // Some refusals are recorded without an end; they ended when they started.
        let at = row["ended"].as_f64().or_else(|| row["started"].as_f64());
        let Some(at) = at.map(|at| at as i64) else {
            undated += 1;
            continue;
        };
        if at <= ctx.now - RECORD_LOOKBACK {
            continue;
        }
        let role = row["role"].as_str().map(|role| format!("spawner:{role}"));
        let mut route = |leg: &str, cause: Option<&str>| {
            let mut run = Run::new(format!("route:{leg}"), at, cause);
            run.also.clone_from(&role);
            runs.push(run);
        };
        if let Some(attempts) = attempts {
            let last = attempts.iter().rposition(|row| row["status"] != "skipped");
            for (index, attempt) in attempts.iter().enumerate() {
                let reason = attempt["skip_reason"].as_str();
                let reason = reason.or_else(|| friction::recorded_reason(row));
                // A review without a verdict is stored as completed before the run is judged.
                let unjudged = row["role"] == "review"
                    && attempt["status"] == "completed"
                    && (Some(index) != last || row["status"] != "completed");
                let result = match unjudged {
                    // A late cancel overwrites a run that had its verdict: it says nothing.
                    true if Some(index) == last && row["status"] == "cancelled" => None,
                    true => Some(Some("no_verdict: review did not return a verdict")),
                    false => outcome(attempt, reason),
                };
                if let (Some(leg), Some(cause)) = (attempt["leg"]["id"].as_str(), result) {
                    route(leg, cause);
                }
            }
        } else if let (Some(leg), Some(cause)) = (
            row["chosen_leg"]["id"]
                .as_str()
                .or_else(|| row["plan"]["first_leg"]["id"].as_str()),
            cause,
        ) {
            route(leg, cause);
        }
        if let (Some(role), Some(cause)) = (role, cause) {
            runs.push(Run::new(role, at, cause));
        }
    }
    if undated > 0 {
        gap.get_or_insert_with(|| format!("{undated} run records are unreadable: no time"));
    }
    (runs, gap, unread)
}

/// The end of a feeder event file, with whether older lines were left out.
fn tail(ctx: &Context<'_>, path: &Path) -> Result<Option<(bool, Vec<u8>)>, String> {
    let Some(meta) = ctx.probe.stat(path)? else {
        return Ok(None);
    };
    let start = meta.len.saturating_sub(READ_CAP);
    let mut bytes = Vec::new();
    let mut at = start;
    while at < meta.len {
        match ctx.probe.file_chunk(path, Some(meta.id), at)? {
            Some(chunk) if chunk.start == at && !chunk.bytes.is_empty() => {
                at += chunk.bytes.len() as u64;
                bytes.extend(chunk.bytes);
            }
            _ => break,
        }
    }
    Ok(Some((start > 0, bytes)))
}

/// One run per feeder tick; a host without a feeder has no event file.
pub(super) fn feeder(ctx: &Context<'_>) -> (Vec<Run>, Option<String>) {
    let mut runs = Vec::new();
    let mut unreadable = 0;
    let mut cut = false;
    let current = ctx.home.join(FEEDER);
    for path in [current.with_file_name("events.jsonl.1"), current] {
        let (truncated, bytes) = match tail(ctx, &path) {
            Ok(Some(read)) => read,
            Ok(None) => continue,
            Err(error) => return (runs, Some(format!("feeder events unreadable: {error}"))),
        };
        // A tail read starts inside a line; a line without its end is still being written.
        let lines = bytes.split_inclusive(|byte| *byte == b'\n');
        let mut first = true;
        for line in lines.skip(usize::from(truncated)) {
            if line.last() != Some(&b'\n') {
                continue;
            }
            let row = serde_json::from_slice::<Value>(line).ok();
            let at = row
                .as_ref()
                .and_then(|row| row["at"].as_str())
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
            let (Some(row), Some(at)) = (row, at) else {
                unreadable += 1;
                continue;
            };
            let at = at.timestamp();
            cut |= truncated && std::mem::take(&mut first) && at > ctx.now - LOOKBACK;
            // A damaged line that older lines follow lies before the window.
            if at <= ctx.now - LOOKBACK {
                unreadable = 0;
            }
            if row["dry_run"] != true && at > ctx.now - RECORD_LOOKBACK {
                runs.push(Run::new(super::FEEDER, at, reported(&row).as_deref()));
            }
        }
    }
    let gap = if cut {
        Some("feeder events cover only a part of the window".into())
    } else {
        (unreadable > 0).then(|| format!("{unreadable} feeder events are unreadable"))
    };
    (runs, gap)
}
