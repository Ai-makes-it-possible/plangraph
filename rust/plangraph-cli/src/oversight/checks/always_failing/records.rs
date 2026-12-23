//! The refusal records of the spawner, its routes and the feeder.
use super::super::{friction, operational::sources};
use super::{Context, Run, LOOKBACK};
use pg_worker_core::hosts::HostRegistry;
use serde_json::Value;

const FEEDER: &str = ".local/state/plangraph/feeder/events.jsonl";
const READ_CAP: u64 = 8 * 1024 * 1024;

/// The failure that a structured line reports, whatever its exit status was.
pub(in crate::oversight::checks) fn reported(row: &Value) -> Option<String> {
    if row["dry_run"] == true {
        return None;
    }
    let why = || row["reason"].as_str().unwrap_or("unspecified failure");
    if let Some(error) = row["error"].as_str().filter(|error| !error.is_empty()) {
        return Some(error.to_owned());
    }
    let refused = row["decision"] == "refused" && !routine(row);
    let failed = matches!(row["status"].as_str(), Some("refused" | "failed"));
    if row["error"] == true || refused || failed {
        return Some(why().to_owned());
    }
    (row["alarm"] == true && row["freed_bytes"] == 0).then(|| "alarm without effect".into())
}

/// A refusal for nothing but the feeder's own limits is the feeder doing its work.
fn routine(row: &Value) -> bool {
    let set = |field: &str| row[field].as_array().filter(|rows| !rows.is_empty());
    match (set("refusals"), set("routine_reasons")) {
        (Some(all), Some(routine)) => all.iter().all(|reason| routine.contains(reason)),
        _ => false,
    }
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
    let registry = crate::paths::config_from_env(ctx.home, ctx.env).join("hosts.json");
    let registry = HostRegistry::load(&registry).ok();
    // A record that another host wrote says nothing about this host.
    let local = |host: &str| {
        host == ctx.host
            || host == "local"
            || registry.as_ref().is_some_and(|hosts| {
                hosts
                    .resolve(host)
                    .is_some_and(|entry| entry.id == hosts.self_host().id)
            })
    };
    rows.retain(|row| row["host"].as_str().is_none_or(local));
    Ok((rows, gap))
}

/// One run per spawner record for its role, and one for the route it took.
pub(super) fn spawner(ctx: &Context<'_>) -> (Vec<Run>, Option<String>) {
    let (rows, mut gap) = match run_records(ctx) {
        Ok(read) => read,
        Err(error) => return (Vec::new(), Some(error)),
    };
    let mut runs = Vec::new();
    let mut undated = 0;
    for row in rows.iter().filter(|row| row["dry_run"] != true) {
        let cause = match friction::failed_run(row) {
            Some(true) => Some(friction::recorded_reason(row).unwrap_or("unspecified failure")),
            _ if row["status"] == "completed" => None,
            _ => continue,
        };
        // Some refusals are recorded without an end; they ended when they started.
        let at = row["ended"].as_f64().or_else(|| row["started"].as_f64());
        let Some(at) = at.map(|at| at as i64) else {
            undated += 1;
            continue;
        };
        if at <= ctx.now - LOOKBACK {
            continue;
        }
        let role = row["role"].as_str().map(|role| format!("spawner:{role}"));
        let leg = row["chosen_leg"]["id"]
            .as_str()
            .or_else(|| row["plan"]["first_leg"]["id"].as_str());
        if let Some(leg) = leg {
            let mut run = Run::new(format!("route:{leg}"), at, cause);
            run.also.clone_from(&role);
            runs.push(run);
        }
        if let Some(role) = role {
            runs.push(Run::new(role, at, cause));
        }
    }
    if undated > 0 {
        gap.get_or_insert_with(|| format!("{undated} run records are unreadable: no time"));
    }
    (runs, gap)
}

/// One run per feeder tick; a host without a feeder has no event file.
pub(super) fn feeder(ctx: &Context<'_>) -> (Vec<Run>, Option<String>) {
    let mut runs = Vec::new();
    let mut unreadable = 0;
    let current = ctx.home.join(FEEDER);
    for path in [current.with_file_name("events.jsonl.1"), current] {
        let read = ctx.probe.stat(&path).and_then(|meta| match meta {
            Some(meta) => {
                ctx.probe
                    .file_chunk(&path, Some(meta.id), meta.len.saturating_sub(READ_CAP))
            }
            None => Ok(None),
        });
        let chunk = match read {
            Ok(Some(chunk)) => chunk,
            Ok(None) => continue,
            Err(error) => return (runs, Some(format!("feeder events unreadable: {error}"))),
        };
        // A tail read starts inside a line; a line without its end is still being written.
        let lines = chunk.bytes.split_inclusive(|byte| *byte == b'\n');
        for line in lines.skip(usize::from(chunk.start > 0)) {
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
            if row["dry_run"] != true && at > ctx.now - LOOKBACK {
                runs.push(Run::new("feeder", at, reported(&row).as_deref()));
            }
        }
    }
    let gap = (unreadable > 0).then(|| format!("{unreadable} feeder events are unreadable"));
    (runs, gap)
}
