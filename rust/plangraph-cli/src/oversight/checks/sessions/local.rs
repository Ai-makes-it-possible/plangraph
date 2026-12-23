use super::{Context, Session, Usage};
use pg_session_resume::host::{Host, Process};
use pg_session_resume::record::{Agent, Record};
use pg_session_resume::system::{
    claude_config_dir, codex_rollouts, job_state_path, transcript_path, System, EXIT_WAIT_MS,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

const TAIL: u64 = 256 * 1024;

/// Read live tracked sessions and their most recent activity.
pub(super) fn read(
    ctx: &Context<'_>,
    include_usage: bool,
) -> Result<(Vec<Session>, usize), String> {
    let routing = ctx
        .probe
        .setting("ROUTING_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.home.join(".local/state/routing"));
    let records = routing.join("launch/sessions");
    let host = System {
        proc_root: PathBuf::from("/proc"),
        exit_wait_ms: EXIT_WAIT_MS,
        log_file: routing.join("session-resume.log"),
        log_failed: false,
    };
    let config = claude_config_dir(
        ctx.home,
        ctx.probe
            .setting("CLAUDE_CONFIG_DIR")
            .or_else(|| ctx.env.get("CLAUDE_CONFIG_DIR").map(String::as_str))
            .map(Path::new),
    );
    let mut sessions = Vec::new();
    let mut unreadable = 0;
    for path in ctx.probe.list_dir(&records)? {
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        match read_one(ctx, &host, &config, path, include_usage) {
            Ok(Some(session)) => sessions.push(session),
            Ok(None) => (),
            Err(_) => unreadable += 1,
        }
    }
    Ok((sessions, unreadable))
}

/// Read one launch record so an unreadable file or process cannot hide other sessions.
fn read_one(
    ctx: &Context<'_>,
    host: &System,
    claude_config: &Path,
    path: PathBuf,
    include_usage: bool,
) -> Result<Option<Session>, String> {
    let Some(bytes) = ctx.probe.read_file(&path)? else {
        return Ok(None);
    };
    let value = serde_json::from_slice(&bytes).map_err(|_| "invalid launch session record")?;
    let record = Record { path, value };
    if record.stopped() {
        return Ok(None);
    }
    let (runtime_open, children, runtime_activity) = if record.agent() == Agent::Claude {
        let path =
            job_state_path(claude_config, &record).ok_or("Claude launch has no job identity")?;
        let bytes = ctx
            .probe
            .read_file(&path)?
            .ok_or("Claude job state is missing")?;
        let job = std::str::from_utf8(&bytes)
            .ok()
            .and_then(pg_session_resume::system::parse_job_state)
            .ok_or("invalid Claude job state")?;
        if job.state == "stopped" {
            return Ok(None);
        }
        let children = job.tasks.map(|tasks| tasks > 0);
        let open = if job.state == "working" {
            Some(true)
        } else {
            children
        };
        (
            open,
            children,
            ctx.probe.stat(&path)?.map(|meta| meta.modified),
        )
    } else {
        let pid = record
            .u64("pid")
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
            .ok_or("missing launcher PID")?;
        let start = record
            .u64("pid_start")
            .ok_or("missing launcher start time")?;
        match host.process(pid) {
            Process::Live(found) if found == start => (),
            Process::Live(_) | Process::Gone => return Ok(None),
            Process::Unknown => return Err("cannot read launcher process identity".into()),
        }
        (
            host.turn_ended(&record).map(|ended| !ended),
            host.has_children(pid),
            host.activity_ts(&record)
                .and_then(|at| i64::try_from(at).ok()),
        )
    };
    let id = record
        .handle()
        .map(str::to_owned)
        .unwrap_or_else(|| record.label());
    let role = session_role(&record);
    let transcript = source(ctx, claude_config, &record)?;
    let activity = transcript
        .as_ref()
        .map(|path| ctx.probe.stat(path))
        .transpose()?
        .flatten()
        .map(|meta| meta.modified)
        .max(runtime_activity);
    let open = if ctx.check.id != "session.silent" {
        None
    } else if record.agent() == Agent::Claude || runtime_open.is_some() {
        runtime_open
    } else {
        let from_record = record
            .value
            .get("open_task")
            .and_then(Value::as_bool)
            .or_else(|| {
                record
                    .value
                    .get("tasks")
                    .and_then(Value::as_u64)
                    .map(|tasks| tasks > 0)
            });
        match (from_record, transcript.as_deref()) {
            (Some(open), _) => Some(open),
            (None, Some(path)) => tail_rows(ctx, path)?.iter().find_map(task_marker),
            (None, None) => None,
        }
    };
    let usage = if include_usage {
        transcript
            .as_ref()
            .map(|path| usage(ctx, &record, path))
            .transpose()?
            .flatten()
    } else {
        None
    };
    Ok(Some(Session {
        id,
        role,
        activity,
        open,
        children,
        usage,
    }))
}

/// Read the launcher's role, with support for historical role fields and counter names.
fn session_role(record: &Record) -> String {
    record
        .str("name")
        .or_else(|| record.str("role"))
        .or_else(|| {
            let (role, counter) = record.str("session_name")?.rsplit_once('-')?;
            (!role.is_empty() && !counter.is_empty() && counter.bytes().all(|b| b.is_ascii_digit()))
                .then_some(role)
        })
        .unwrap_or("unknown")
        .to_owned()
}

/// Resolve the transcript location for a tracked session.
fn source(
    ctx: &Context<'_>,
    claude_config: &Path,
    record: &Record,
) -> Result<Option<PathBuf>, String> {
    if let Some(path) = record.str("transcript_path").or_else(|| {
        (record.agent() != Agent::OpenCode)
            .then(|| record.str("activity_path"))
            .flatten()
    }) {
        return Ok(Some(path.into()));
    }
    let Some(handle) = record.handle() else {
        return Ok(None);
    };
    match record.agent() {
        Agent::Claude => Ok(record
            .str("cwd")
            .map(|cwd| transcript_path(claude_config, cwd, handle))),
        Agent::Codex => {
            let mut newest = None;
            for path in codex_rollouts(ctx.home, handle) {
                if let Some(meta) = ctx.probe.stat(&path)? {
                    if newest.as_ref().is_none_or(|(at, _)| meta.modified >= *at) {
                        newest = Some((meta.modified, path));
                    }
                }
            }
            Ok(newest.map(|(_, path)| path))
        }
        Agent::OpenCode => Ok(None),
    }
}

/// Read complete JSON records from the last part of a transcript.
fn tail_rows(ctx: &Context<'_>, path: &Path) -> Result<Vec<Value>, String> {
    let Some(meta) = ctx.probe.stat(path)? else {
        return Ok(vec![]);
    };
    let start = meta.len.saturating_sub(TAIL);
    let chunk = ctx.probe.file_chunk(path, Some(meta.id), start);
    let Some(chunk) = chunk.map_err(|error| error.to_string())? else {
        return Ok(vec![]);
    };
    let text = if chunk.start > 0 {
        chunk
            .bytes
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(&[] as &[u8], |index| &chunk.bytes[index + 1..])
    } else {
        &chunk.bytes
    };
    Ok(text
        .rsplit(|&byte| byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

/// Interpret open-task evidence in a transcript event.
fn task_marker(value: &Value) -> Option<bool> {
    let kind = if value["type"] == "event_msg" {
        value["payload"]["type"].as_str()?
    } else {
        value["type"].as_str()?
    };
    match kind {
        "task_started" | "turn_started" | "turn.started" => Some(true),
        "task_complete" | "turn_completed" | "turn.completed" | "turn_aborted" | "task_aborted" => {
            Some(false)
        }
        _ => None,
    }
}

/// Read usage and context window evidence for one session.
fn usage(ctx: &Context<'_>, record: &Record, path: &Path) -> Result<Option<Usage>, String> {
    let Some(meta) = ctx.probe.stat(path)? else {
        return Ok(None);
    };
    for value in tail_rows(ctx, path)? {
        if record.agent() == Agent::Claude
            && (value["type"] != "assistant" || value["isSidechain"] == true)
        {
            continue;
        }
        let codex = &value["payload"]["info"];
        let camel = &value["message"]["usage"];
        let fallback = &value["usage"];
        let used = if let Some(input) = codex["last_token_usage"]["input_tokens"].as_u64() {
            Some(input)
        } else if let Some(input) = camel["input_tokens"].as_u64() {
            Some(
                input
                    .saturating_add(camel["cache_read_input_tokens"].as_u64().unwrap_or(0))
                    .saturating_add(camel["cache_creation_input_tokens"].as_u64().unwrap_or(0)),
            )
        } else {
            fallback["input_tokens"].as_u64()
        };
        let Some(used) = used else { continue };
        let window = codex["model_context_window"]
            .as_u64()
            .or_else(|| record.u64("context_window"));
        let window = match window {
            Some(window) => Some(window),
            None => registry_window(ctx, record.str("model"))?,
        };
        let at = value["timestamp"]
            .as_str()
            .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
            .map_or(meta.modified, |time| time.timestamp());
        return Ok(window
            .filter(|&window| window > 0)
            .map(|window| Usage { at, used, window }));
    }
    Ok(None)
}

/// Look up a model's context window in the registry.
fn registry_window(ctx: &Context<'_>, model: Option<&str>) -> Result<Option<u64>, String> {
    let (Some(model), Some(path)) = (model, ctx.probe.setting("PLANGRAPH_MODEL_REGISTRY")) else {
        return Ok(None);
    };
    let Some(bytes) = ctx.probe.read_file(Path::new(path))? else {
        return Ok(None);
    };
    let registry: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid model registry")?;
    Ok(model_window(&registry, model))
}

/// Resolve a window from canonical and older registry layouts.
fn model_window(registry: &Value, model: &str) -> Option<u64> {
    let models = &registry["models"];
    let row = models
        .as_array()
        .and_then(|models| models.iter().find(|row| row["id"] == model))
        .or_else(|| models.get(model));
    row.and_then(|row| {
        row["context_advertised"]
            .as_u64()
            .or_else(|| row["context_usable"]["tokens"].as_u64())
            .or_else(|| row["context_window"].as_u64())
            .or_else(|| row["context_tokens"].as_u64())
    })
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
