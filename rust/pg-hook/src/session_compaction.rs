//! Post-compaction recovery and handover guidance for opted-in Claude launches.

mod attendance;
mod recovery;

use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use pg_worker_core::{
    lockfile::{lock_private, LockError},
    run::{record_file::open_record, record_io::atomic_write_private},
};

const INPUT_LIMIT: u64 = 1024 * 1024;
const RECORD_LIMIT: u64 = 256 * 1024;
const DIAGNOSTIC_HISTORY: usize = 32;
const COUNT_REACHED: &str = "compaction count limit already reached";
const AGE_REACHED: &str = "session age limit already reached";

/// Read the event and emit at most one piece of Claude hook context.
pub fn run(directory: &Path, input: impl Read, mut output: impl Write) -> io::Result<i32> {
    let mut bytes = Vec::new();
    input.take(INPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return Err(io::Error::other("session-compaction event is too large"));
    }
    let event: Value = serde_json::from_slice(&bytes)?;
    let kind = event["hook_event_name"].as_str().unwrap_or_default();
    if !matches!(kind, "SessionStart" | "PreCompact" | "PostToolUse")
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
    let generation_path = directory.join(format!("{sid}.compaction-generation.json"));
    let window = read_json(&generation_path);
    if kind == "PreCompact" {
        if let Some(record) = &record {
            if let Err(error) = recovery::record_freshness(&generation_path, &window, record) {
                eprintln!("session-compaction: cannot record handoff freshness: {error}");
            }
        }
        return Ok(0);
    }
    let context = if kind == "SessionStart" {
        let mut context = recovery::context(record.as_ref(), window["fresh"].as_bool());
        if let Err(error) = mark_compaction(&generation_path) {
            eprintln!("session-compaction: cannot mark compaction: {error}");
            recover_pending_orders(directory, sid, record.as_ref(), &mut context);
        }
        Some(context)
    } else {
        post_tool(
            directory,
            &generation_path,
            sid,
            &event,
            &guard,
            record.as_ref(),
        )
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

/// Publish a generation independently of any tool event already evaluating a notice.
fn mark_compaction(path: &Path) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let generation = json!({"boundary_ns": now as u64});
    atomic_write_private(path, generation.to_string().as_bytes())
}

/// Recover known pending orders when a failed write cannot re-arm the next tool event.
fn recover_pending_orders(
    directory: &Path,
    sid: &str,
    record: Option<&Value>,
    context: &mut String,
) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok();
    let until = guard_state_dir()
        .and_then(|dir| read_json(&dir.join(format!("{sid}.attended.json")))["until"].as_f64());
    if until
        .zip(now)
        .is_some_and(|(until, now)| until > now.as_secs_f64())
    {
        return;
    }
    let previous = read_json(&directory.join(format!("{sid}.compaction-notice.json")));
    let reasons: Vec<_> = [("over_count", COUNT_REACHED), ("over_age", AGE_REACHED)]
        .into_iter()
        .filter_map(|(key, reason)| (previous[key] == true).then_some(reason))
        .collect();
    if !reasons.is_empty() {
        let order = handoff(
            "Pending handover after compaction:",
            &reasons.join(", "),
            record.unwrap_or(&Value::Null),
        );
        context.push_str(&format!("\n\n{order}"));
    }
}

/// Publish changed notice state while the session lock is held and report if it is current.
fn save_notices(path: &Path, previous: &Value, notices: &Value) -> bool {
    if notices != previous {
        if let Err(error) = atomic_write_private(path, notices.to_string().as_bytes()) {
            eprintln!("session-compaction: cannot save notice state: {error}");
            return false;
        }
    }
    true
}

/// Read a small JSON document from a regular file.
fn read_json(path: &Path) -> Value {
    let result = || -> io::Result<Value> {
        let mut bytes = Vec::new();
        open_record(path)?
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
    generation_path: &Path,
    sid: &str,
    event: &Value,
    guard: &Value,
    record: Option<&Value>,
) -> Option<String> {
    // Parallel tool events must advance one cursor and publish each notice once.
    let lock_path = directory.join(format!("{sid}.compaction.lock"));
    let _lock = match lock_private(&lock_path, Duration::from_secs(3)) {
        Ok(lock) => Some(lock),
        Err(LockError::Timeout) => return None,
        Err(error) => {
            eprintln!("session-compaction: cannot lock notice state: {error}");
            None
        }
    };
    let window = read_json(generation_path);
    let generation = window["boundary_ns"]
        .as_u64()
        .map(|number| json!(number))
        .or_else(|| window.is_string().then_some(window))
        .unwrap_or(Value::Null);
    let evidence = usage(directory, sid, event);
    let notice_path = directory.join(format!("{sid}.compaction-notice.json"));
    let previous = read_json(&notice_path);
    let guard_state = guard_state_dir();
    let warning = guard_state
        .as_ref()
        .map(|path| path.join(format!("{sid}.json")));
    let lease = guard_state.map(|path| path.join(format!("{sid}.attended.json")));
    if lease
        .as_deref()
        .is_some_and(|path| attendance::refresh(path, event, guard))
    {
        return None;
    }
    let lease_end = lease
        .as_deref()
        .and_then(|path| read_json(path)["until"].as_f64());
    let resume = lease_end.is_some();
    let reannounce = resume || generation != previous["generation"];
    let hard_rearm = resume || previous["hard_rearm"] == true;
    let reannounce_hard = hard_rearm || generation != previous["hard_generation"];
    let mut diagnostics = Vec::new();
    let mut reasons = Vec::new();
    let usage = evidence.as_ref().ok();
    let fill = usage.and_then(|usage| usage["fill"].as_u64());
    let hard = guard["hard"].as_u64().filter(|&hard| hard > 0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok();
    let record = record.unwrap_or(&Value::Null);
    let hard_reached = fill.zip(hard).filter(|(ctx, hard)| ctx >= hard);
    let mut hard_warning = false;
    if let Some((ctx, _)) = hard_reached {
        let previous = warning.as_deref().map_or(Value::Null, read_json);
        let reemit = reannounce_hard
            || previous["level"] != "hard"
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
    let exact = usage.and_then(|usage| usage["count"].as_u64());
    let lower = usage.and_then(|usage| usage["count_lower_bound"].as_u64());
    let count = exact.or(lower);
    let count_limit = positive(&limits["max_compactions"]);
    let mut over_count = previous["over_count"] == true;
    match count.zip(count_limit) {
        Some((count, limit)) if count >= limit => {
            reasons.push(format!("{count} compactions (limit {limit})"));
            over_count = true;
        }
        Some(_) if exact.is_some() => over_count = false,
        _ if reannounce && over_count => reasons.push(COUNT_REACHED.into()),
        _ => {}
    }
    if exact.zip(count_limit).is_none() {
        let cause = match &evidence {
            Ok(usage) => usage["count_error"]
                .as_str()
                .unwrap_or("count or policy limit missing")
                .to_owned(),
            Err(error) => error.to_string(),
        };
        diagnostics.push(format!("Compaction count unavailable: {cause}."));
    }
    if let Some(gap) = usage.and_then(|usage| usage["count_gap"].as_str()) {
        diagnostics.push(format!("Compaction count may be low: {gap}."));
    }
    let age = now
        .zip(positive(&record["started_at"]))
        .and_then(|(now, start)| now.as_secs().checked_sub(start));
    let mut over_age = previous["over_age"] == true;
    if let Some((age, limit)) = age.zip(positive(&limits["max_age_s"])) {
        over_age = age >= limit;
        if over_age {
            reasons.push(format!("session age {age}s (limit {limit}s)"));
        }
    } else {
        if reannounce && over_age {
            reasons.push(AGE_REACHED.into());
        }
        diagnostics
            .push("Session start time or age limit unavailable in the launch record.".into());
    }
    if fill.is_none() || hard.is_none() {
        diagnostics.push("Context fill or hard cap unavailable.".into());
    }
    let seen = remember_diagnostics(&previous["diagnostics"], &mut diagnostics);
    let hard_generation = if fill.zip(hard).is_some() {
        &generation
    } else {
        &previous["hard_generation"]
    };
    let update_sent = previous["generation"] == generation && previous["update_sent"] == true;
    let update = (!update_sent)
        .then(|| recovery::update_notice(record, guard, fill))
        .flatten();
    let notices = json!({
        "update_sent": update_sent || update.is_some(),
        "over_count":over_count, "over_age":over_age, "diagnostics":seen,
        "generation":generation, "hard_generation":hard_generation,
        "hard_rearm":hard_rearm && fill.zip(hard).is_none(),
    });
    let saved = save_notices(&notice_path, &previous, &notices);
    // Keep an expired lease until the notice state captures the re-arm. Clear a lease
    // whose proof was lost while it was active so it no longer suppresses the watchdog.
    let still_active = lease_end
        .zip(now)
        .is_some_and(|(end, now)| end > now.as_secs_f64());
    if let Some(lease) = lease.filter(|_| saved || still_active) {
        let _ = fs::remove_file(lease);
    }
    if hard_warning
        || over_count && (reannounce || previous["over_count"] != true)
        || over_age && (reannounce || previous["over_age"] != true)
    {
        let marker = if let Some((ctx, hard)) = hard_reached {
            reasons.insert(0, format!("ctx={}k >= {}k", ctx / 1000, hard / 1000));
            "HARD-CAP"
        } else {
            "HANDOFF-NOW"
        };
        diagnostics.insert(0, handoff(marker, &reasons.join(", "), record));
    }
    if let Some(update) = update {
        diagnostics.push(update);
    }
    (!diagnostics.is_empty()).then(|| diagnostics.join("\n"))
}

/// Keep recently issued diagnostics across clean reads without unbounded state growth.
fn remember_diagnostics(previous: &Value, diagnostics: &mut Vec<String>) -> Vec<Value> {
    let mut seen = previous.as_array().cloned().unwrap_or_default();
    diagnostics.retain(|line| {
        if seen.iter().any(|item| item == line.as_str()) {
            return false;
        }
        seen.push(json!(line));
        true
    });
    seen.drain(..seen.len().saturating_sub(DIAGNOSTIC_HISTORY));
    seen
}

/// Read a positive serialized launch limit or timestamp.
fn positive(value: &Value) -> Option<u64> {
    value.as_u64().filter(|&number| number > 0)
}

/// Locate the watchdog's hard-cap warning and attendance lease directory.
fn guard_state_dir() -> Option<PathBuf> {
    env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(|home| PathBuf::from(home).join(".local/state"))
        })
        .map(|root| root.join("autoos/ctx-guard"))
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
    let destination = record["state_file"]
        .as_str()
        .map_or_else(String::new, |path| format!(" Use the handoff at {path:?}."));
    format!(
        "{marker} {reason}: follow the fleet-handoff skill for your handoff, card and closeout.{destination} \
        After `handoff-check <card> --log` passes, run `python3 {guard} ready <handoff-path>`."
    )
}
