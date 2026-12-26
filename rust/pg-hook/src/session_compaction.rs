//! Post-compaction recovery and handover guidance for opted-in Claude launches.

mod recovery;

use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use pg_worker_core::run::record_io::atomic_write_private;

const INPUT_LIMIT: u64 = 1024 * 1024;
const RECORD_LIMIT: u64 = 256 * 1024;

/// Read the event and emit at most one piece of Claude hook context.
pub fn run(directory: &Path, input: impl Read, mut output: impl Write) -> io::Result<i32> {
    let mut bytes = Vec::new();
    input.take(INPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return Err(io::Error::other("session-compaction event is too large"));
    }
    let event: Value = serde_json::from_slice(&bytes)?;
    let kind = event["hook_event_name"].as_str().unwrap_or_default();
    if !matches!(kind, "SessionStart" | "PostToolUse")
        || kind == "SessionStart" && event["source"] != "compact"
        || event["agent_id"].as_str().is_some_and(|id| !id.is_empty())
    {
        return Ok(0);
    }
    let Some(sid) = event["session_id"]
        .as_str()
        .filter(|id| pg_worker_core::turn_budget::safe_name(id) && !id.contains('.'))
    else {
        return Err(io::Error::other(
            "session-compaction event has no valid session id",
        ));
    };
    let guard = read_json(&directory.join(format!("{sid}.json")));
    let record = guard["compaction_record"]
        .as_str()
        .map(|path| read_json(Path::new(path)))
        .filter(|record| record["session_id"] == sid);
    let context = if kind == "SessionStart" {
        Some(recovery::context(record.as_ref()))
    } else {
        post_tool(directory, sid, &event, &guard, record.as_ref())
    };
    if let Some(context) = context {
        writeln!(
            output,
            "{}",
            json!({"hookSpecificOutput": {
                "hookEventName": kind, "additionalContext": context,
            }})
        )?;
    }
    Ok(0)
}

/// Read a small JSON document from a regular file.
fn read_json(path: &Path) -> Value {
    let result = || -> io::Result<Value> {
        if !fs::metadata(path)?.is_file() {
            return Err(io::Error::other("record is not a regular file"));
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(RECORD_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > RECORD_LIMIT {
            return Err(io::Error::other("record is too large"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    };
    result().unwrap_or(Value::Null)
}

/// Query the shared transcript reader and persist its cursor beside the session override.
fn usage(directory: &Path, sid: &str, event: &Value) -> io::Result<Value> {
    let transcript = event["transcript_path"]
        .as_str()
        .filter(|path| !path.is_empty())
        .ok_or_else(|| io::Error::other("event has no transcript path"))?;
    let cursor = directory.join(format!("{sid}.compaction-scan.json"));
    let reader = env::var_os("PLANGRAPH_TEST_FLEET_SPAWND").unwrap_or_else(|| "pg-spawnd".into());
    let mut command = Command::new(reader);
    command.args([
        "context-usage",
        transcript,
        "--compactions",
        &read_json(&cursor).to_string(),
    ]);
    let output = pg_worker_core::host_command::output(&mut command, Duration::from_secs(5))?;
    let usage: Value = serde_json::from_slice(&output)?;
    if usage["cursor"].is_object() {
        if let Err(error) = atomic_write_private(&cursor, usage["cursor"].to_string().as_bytes()) {
            eprintln!("session-compaction: cannot save transcript cursor: {error}");
        }
    }
    Ok(usage)
}

/// Evaluate the hard cap first, then the two independent handover limits.
fn post_tool(
    directory: &Path,
    sid: &str,
    event: &Value,
    guard: &Value,
    record: Option<&Value>,
) -> Option<String> {
    let evidence = usage(directory, sid, event);
    let mut diagnostics = Vec::new();
    let mut reasons = Vec::new();
    let usage = evidence.as_ref().ok();
    let fill = usage.and_then(|usage| usage["fill"].as_u64());
    let hard = guard["hard"].as_u64().filter(|&hard| hard > 0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok();
    let warning =
        state_home().map(|state| state.join("autoos/ctx-guard").join(format!("{sid}.json")));
    let record = record.unwrap_or(&Value::Null);
    let hard_reached = fill.zip(hard).filter(|(ctx, hard)| ctx >= hard);
    let mut hard_warning = false;
    if let Some((ctx, _)) = hard_reached {
        let previous = warning.as_deref().map_or(Value::Null, read_json);
        let reemit = previous["level"] != "hard"
            || previous["ctx"]
                .as_u64()
                .is_none_or(|old| ctx < old || ctx - old >= 10_000);
        if reemit {
            hard_warning = true;
            if let Some(warning) = warning {
                let data = json!({"session_id": sid, "cwd": event["cwd"], "ctx": ctx,
                    "ts": now.map(|time| time.as_secs()), "level": "hard"});
                if let Err(error) = atomic_write_private(&warning, data.to_string().as_bytes()) {
                    eprintln!("session-compaction: cannot save hard-cap warning: {error}");
                }
            }
        }
    } else if let Some(warning) = warning.filter(|_| fill.zip(hard).is_some()) {
        let _ = fs::remove_file(warning);
    }
    let limits = &record["compaction_limits"];
    let count = usage.and_then(|usage| usage["count"].as_u64());
    if let Some((count, limit)) = count.zip(positive(&limits["max_compactions"])) {
        if count >= limit {
            reasons.push(format!("{count} compactions (limit {limit})"));
        }
    } else {
        let cause = match &evidence {
            Ok(usage) => usage["count_error"]
                .as_str()
                .unwrap_or("count or policy limit missing")
                .to_owned(),
            Err(error) => error.to_string(),
        };
        diagnostics.push(format!("Compaction count unavailable: {cause}."));
    }
    let age = now
        .zip(positive(&record["started_at"]))
        .and_then(|(now, start)| now.as_secs().checked_sub(start));
    if let Some((age, limit)) = age.zip(positive(&limits["max_age_s"])) {
        if age >= limit {
            reasons.push(format!("session age {age}s (limit {limit}s)"));
        }
    } else {
        diagnostics
            .push("Session start time or age limit unavailable in the launch record.".into());
    }
    if fill.is_none() || hard.is_none() {
        diagnostics.push("Context fill or hard cap unavailable.".into());
    }
    if hard_warning || !reasons.is_empty() {
        let marker = if let Some((ctx, hard)) = hard_reached {
            reasons.insert(0, format!("ctx={}k >= {}k", ctx / 1000, hard / 1000));
            "HARD-CAP"
        } else {
            "HANDOFF-NOW"
        };
        diagnostics.insert(0, handoff(marker, &reasons.join(", "), record));
    }
    (!diagnostics.is_empty()).then(|| diagnostics.join("\n"))
}

/// Read a positive serialized launch limit or timestamp.
fn positive(value: &Value) -> Option<u64> {
    value.as_u64().filter(|&number| number > 0)
}

/// Locate the existing hard-cap warning directory from the guard's state root.
fn state_home() -> Option<PathBuf> {
    env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(|home| PathBuf::from(home).join(".local/state"))
        })
}

/// Emit the ready command and card instructions used by the fleet handover protocol.
fn handoff(marker: &str, reason: &str, record: &Value) -> String {
    let home = env::var_os("HOME").unwrap_or_default();
    let installed = PathBuf::from(home).join(".local/share/plangraph/hooks/context_guard.py");
    let adjacent = env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("context_guard.py")))
        .filter(|path| path.is_file());
    let guard = adjacent.unwrap_or(installed);
    let guard = guard.to_string_lossy();
    let guard = shlex::try_quote(&guard).unwrap_or_else(|_| "context_guard.py".into());
    let destination = record["handoff"].as_str().filter(|path| !path.is_empty());
    let target = destination
        .and_then(|path| shlex::try_quote(path).ok())
        .unwrap_or_else(|| "<handoff-path>".into());
    let display = destination.unwrap_or("your private handoff path");
    format!("{marker} {reason}: at the next natural stop, write your handoff to {display}, \
        then run `python3 {guard} ready {target}` (and SendMessage RECYCLE-READY <path> to your parent if your brief says so). \
        Card: fleet-handoff skill format (Goal, Keeper, Done, In flight, Planned, Open, Traps, Drill-down; \
        max 40 lines, next to the handoff as <stem>.card.md); run `handoff-check <card> --log` before ready. \
        If you are a subagent, finish your task and report; this does not apply to you.")
}
