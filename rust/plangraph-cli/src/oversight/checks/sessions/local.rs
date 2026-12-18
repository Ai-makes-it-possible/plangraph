use super::{Context, Session, Usage};
use pg_session_resume::host::{Host, Process};
use pg_session_resume::record::{Agent, Record};
use pg_session_resume::system::{codex_rollouts, transcript_path, System, EXIT_WAIT_MS};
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
    let mut sessions = Vec::new();
    let mut unreadable = 0;
    for path in ctx.probe.list_dir(&records)? {
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        match read_one(ctx, &host, path, include_usage) {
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
    path: PathBuf,
    include_usage: bool,
) -> Result<Option<Session>, String> {
    let Some(bytes) = ctx.probe.read_file(&path)? else {
        return Ok(None);
    };
    let value = serde_json::from_slice(&bytes).map_err(|_| "invalid launch session record")?;
    let record = Record { path, value };
    let Some(pid) = record.u64("pid").and_then(|pid| u32::try_from(pid).ok()) else {
        return Ok(None);
    };
    if record.stopped() {
        return Ok(None);
    }
    match host.process(pid) {
        Process::Live(start) if record.u64("pid_start") == Some(start) => (),
        Process::Live(_) | Process::Gone => return Ok(None),
        Process::Unknown => return Err("cannot read launcher process identity".into()),
    }
    let id = record
        .handle()
        .map(str::to_owned)
        .unwrap_or_else(|| record.label());
    let role = record.str("role").unwrap_or("unknown").to_owned();
    let transcript = source(ctx, &record)?;
    let activity = transcript
        .as_ref()
        .map(|path| ctx.probe.stat(path))
        .transpose()?
        .flatten()
        .map(|meta| meta.modified)
        .or_else(|| {
            host.activity_ts(&record)
                .and_then(|at| i64::try_from(at).ok())
        });
    let open = if ctx.check.id != "session.silent" {
        None
    } else if record.agent() == Agent::Claude {
        host.job_state(&record).and_then(|job| {
            if job.state == "working" {
                Some(true)
            } else {
                job.tasks.map(|tasks| tasks > 0)
            }
        })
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
        children: host.has_children(pid),
        usage,
    }))
}

/// Resolve the transcript location for a tracked session.
fn source(ctx: &Context<'_>, record: &Record) -> Result<Option<PathBuf>, String> {
    if let Some(path) = record
        .str("activity_path")
        .or_else(|| record.str("transcript_path"))
    {
        return Ok(Some(path.into()));
    }
    let Some(handle) = record.handle() else {
        return Ok(None);
    };
    match record.agent() {
        Agent::Claude => Ok(record
            .str("cwd")
            .map(|cwd| transcript_path(ctx.home, cwd, handle))),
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
    let Some(chunk) = ctx.probe.file_chunk(path, Some(meta.id), start)? else {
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

/// A transcript without a window can use either canonical context field.
#[test]
fn session_uses_canonical_registry_context_fields() {
    let registry = serde_json::json!({"models": {
        "advertised": {"context_advertised": 200000, "context_usable": {"tokens": 120000}},
        "usable": {"context_usable": {"tokens": 32000}}
    }});
    assert_eq!(model_window(&registry, "advertised"), Some(200000));
    assert_eq!(model_window(&registry, "usable"), Some(32000));
    assert_eq!(model_window(&registry, "unknown"), None);
}

#[cfg(test)]
#[test]
fn codex_rollout_resolver_preserves_the_runtime_path_shape() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".codex/sessions/2026/12/03");
    std::fs::create_dir_all(&dir).unwrap();
    let matching = dir.join("rollout-fixture-thread-a.jsonl");
    std::fs::write(&matching, "{}\n").unwrap();
    std::fs::write(dir.join("rollout-fixture-thread-b.jsonl"), "{}\n").unwrap();
    assert_eq!(codex_rollouts(home.path(), "thread-a"), [matching]);
    assert_eq!(
        task_marker(&serde_json::json!({"type":"event_msg","payload":{"type":"task_started"}})),
        Some(true)
    );
    assert_eq!(
        task_marker(&serde_json::json!({"type":"event_msg","payload":{"type":"turn_aborted"}})),
        Some(false)
    );
}

/// Launch identity gates live sessions, and the latest transcript tail supplies task and usage.
#[cfg(target_os = "linux")]
#[test]
fn reads_only_the_live_launch_and_its_transcript_tail() {
    use crate::oversight::{config, probe_fake::FakeProbe};
    use pg_worker_core::run::group_unix::proc_start_time;
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let records = home.path().join(".local/state/routing/launch/sessions");
    let transcript = home.path().join("rollout.jsonl");
    let pid = std::process::id();
    let start = proc_start_time(Path::new("/proc"), pid).unwrap();
    let mut probe = FakeProbe::default();
    for (name, pid_start, state) in [
        ("live", start, "running"),
        ("stopped", start, "stopped"),
        ("reused-pid", start + 1, "running"),
    ] {
        let record = json!({
            "agent":"codex", "thread_id":name, "role":"implement", "state":state,
            "pid":pid, "pid_start":pid_start, "transcript_path":transcript,
        });
        probe.file(
            records.join(format!("{name}.json")),
            1,
            100,
            record.to_string(),
        );
    }
    let tail = format!(
        "{}\n{}\n{}\n{}\n",
        " ".repeat(TAIL as usize),
        json!({"type":"event_msg","payload":{"type":"task_complete"}}),
        json!({"type":"event_msg","payload":{"type":"task_started"}}),
        json!({"timestamp":"1970-01-01T00:01:30Z","payload":{"info":{
            "last_token_usage":{"input_tokens":80},"model_context_window":100}}})
    );
    probe.file(transcript, 2, 100, tail);
    probe.file(records.join("corrupt.json"), 3, 100, "{");
    let (rows, missing) = read(
        &Context {
            check: &config::Check::test("session.silent", 60),
            config: &config::Config::parse(config::BUILTIN).unwrap(),
            probe: &probe,
            env: &Default::default(),
            home: home.path(),
            host: "fixture",
            roles: &Default::default(),
            prior: Value::Null,
            now: 100,
            heartbeat_age: None,
        },
        true,
    )
    .unwrap();
    assert_eq!(missing, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "live");
    assert_eq!(rows[0].activity, Some(100));
    assert_eq!(rows[0].open, Some(true));
    let usage = rows[0].usage.as_ref().unwrap();
    assert_eq!((usage.at, usage.used, usage.window), (90, 80, 100));
}
