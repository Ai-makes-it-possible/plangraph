//! Require recorded route exhaustion before an in-process implementer starts.
use pg_worker_core::run::record::RunRecord;
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::PathBuf,
};

use pg_worker_core::writer_prompt::{leading_skill, PREFACE_LINES, ROLE_HEADERS};

/// Recognize an explicit implementer role or the standard writer header at the prompt start.
fn writer_prompt(prompt: &str) -> bool {
    matches!(leading_skill(prompt), Some("implement" | "batch-writer"))
        || prompt
            .trim_start()
            .lines()
            .take(PREFACE_LINES)
            .map(str::trim)
            .any(writer_header)
}

/// Match the shared implementer template or an explicit writer role line.
fn writer_header(first: &str) -> bool {
    let label = first.trim_start_matches('#').trim_start();
    let role = label
        .strip_prefix("Role:")
        .unwrap_or(label)
        .trim_start()
        .split(|ch: char| ch.is_whitespace() || ch == '.')
        .next();
    if matches!(role, Some("implement" | "implementer" | "batch-writer")) {
        return true;
    }
    let headers: Value = serde_json::from_str(ROLE_HEADERS).expect("valid role headers");
    let template = headers["roles"]["implement"]
        .as_str()
        .expect("writer header");
    let (prefix, suffix) = template.split_once("{agent}").expect("agent placeholder");
    first
        .strip_prefix(prefix)
        .is_some_and(|line| line.ends_with(suffix))
}

/// Resolve the attached ID only in the configured spawner state and check its refusal record.
fn route_exhausted(id: &str) -> bool {
    let state = std::env::var_os("PLANGRAPH_SPAWN_STATE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::message_route::home_state().map(|path| path.join("plangraph")));
    let Some(record) = state.and_then(|state| RunRecord::read(&state, id).ok()) else {
        return false;
    };
    let text = |key| record.get(key).and_then(Value::as_str);
    text("run_id") == Some(id)
        && text("role") == Some("implement")
        && text("status") == Some("refused")
        && text("refusal") == Some("SpawnRefused")
        && record.get("exit_code").and_then(Value::as_i64) == Some(2)
        && record.get("ended").is_some_and(Value::is_number)
        && record
            .get("legs")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        && text("error").is_some_and(|error| {
            error == "no eligible leg" || error.starts_with("no eligible leg for ")
        })
}

/// Handle the Agent PreToolUse event and explain any refusal on stderr.
pub(crate) fn hook(input: impl Read, diagnostic: &mut impl Write) -> i32 {
    let refusal = "Use the spawner implement route. For route exhaustion, attach its refusal as Route-Run: followed by the run ID.";
    let Ok(payload) = serde_json::from_reader::<_, Value>(input) else {
        let _ = writeln!(diagnostic, "Invalid Agent hook payload. {refusal}");
        return 2;
    };
    if payload["hook_event_name"] != "PreToolUse" || payload["tool_name"] != "Agent" {
        return 0;
    }
    if let Some(prompt) = payload["tool_input"]["prompt"].as_str() {
        if !writer_prompt(prompt) {
            return 0;
        }
        let mut routes = prompt
            .trim_start()
            .lines()
            .take_while(|line| !line.trim().is_empty())
            .filter_map(|line| line.strip_prefix("Route-Run:").map(str::trim));
        if let Some(id) = routes.next() {
            if routes.next().is_none() && route_exhausted(id) {
                return 0;
            }
        }
    }
    let _ = writeln!(diagnostic, "{refusal}");
    2
}
