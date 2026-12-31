//! A successor must be live and have made a substantive assistant turn.

use super::{session_id, Ctx, Host};
use crate::record_file::{open_record, read_json};
use chrono::DateTime;
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
};

pub(super) fn confirm(host: &dyn Host, ctx: &Ctx, id: &str, launch: Option<(&str, u64)>) -> bool {
    let deadline = host.now() + ctx.confirm_s;
    loop {
        let live = host.roster().is_ok_and(|rows| {
            rows.iter().filter(|row| session_id(row) == id).any(|row| {
                if launch.is_some() {
                    host.ready_process(row)
                        .is_ok_and(|process| process.is_some())
                } else {
                    host.live(row)
                }
            })
        });
        if live && host.assistant_turn_for_job(id, launch) {
            return true;
        }
        if host.now() >= deadline {
            return false;
        }
        host.wait(ctx.step_s);
    }
}

pub(in crate::session::restart) fn project_turn(
    config: &Path,
    id: &str,
    qualifies: impl Fn(&str) -> bool,
) -> bool {
    let Ok(projects) = fs::read_dir(config.join("projects")) else {
        return false;
    };
    projects.flatten().any(|dir| {
        fs::File::open(dir.path().join(format!("{id}.jsonl")))
            .is_ok_and(|file| transcript_turn(file, &qualifies))
    })
}

/// Only the verified successor job can provide a linked confirmation transcript.
fn linked_transcript(config: &Path, id: &str, job: &str) -> Option<fs::File> {
    let state = read_json(&config.join("jobs").join(job).join("state.json")).ok()?;
    if state["sessionId"] != id
        || state["jobId"]
            .as_str()
            .is_some_and(|reported| reported != job)
    {
        return None;
    }
    let path = Path::new(state["linkScanPath"].as_str()?);
    if !path.is_absolute()
        || path
            .extension()
            .is_none_or(|extension| extension != "jsonl")
    {
        return None;
    }
    open_record(path).ok()
}

/// A linked file can contain older conversation history. Verify identity and time on the row.
pub(in crate::session::restart) fn ready_turn(
    config: &Path,
    id: &str,
    job: &str,
    launched_ms: u64,
) -> bool {
    let qualifies = |line: &str| {
        assistant_row(line).is_some_and(|row| {
            row["sessionId"] == id
                && row["timestamp"]
                    .as_str()
                    .and_then(|stamp| DateTime::parse_from_rfc3339(stamp).ok())
                    .and_then(|stamp| u64::try_from(stamp.timestamp_millis()).ok())
                    .is_some_and(|at| at >= launched_ms)
                && substantive(&row)
        })
    };
    linked_transcript(config, id, job).is_some_and(|file| transcript_turn(file, &qualifies))
        || project_turn(config, id, qualifies)
}

fn transcript_turn(file: fs::File, qualifies: &impl Fn(&str) -> bool) -> bool {
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .any(|line| qualifies(&line))
}

fn assistant_row(line: &str) -> Option<Value> {
    let row: Value = serde_json::from_str(line).ok()?;
    (row["type"] == "assistant"
        && row["isSidechain"] != true
        && row["isApiErrorMessage"] != true
        && row["message"]["model"] != "<synthetic>")
        .then_some(row)
}

pub(in crate::session::restart) fn real_assistant_row(line: &str) -> bool {
    assistant_row(line).is_some()
}

pub(in crate::session::restart) fn substantive_assistant_row(line: &str) -> bool {
    assistant_row(line).is_some_and(|row| substantive(&row))
}

fn substantive(row: &Value) -> bool {
    let nonblank = |v: &Value| v.as_str().is_some_and(|text| !text.trim().is_empty());
    let content = &row["message"]["content"];
    nonblank(content)
        || content.as_array().is_some_and(|parts| {
            parts.iter().any(|part| match part["type"].as_str() {
                Some("text") => nonblank(&part["text"]),
                Some("tool_use") => nonblank(&part["name"]) && part["input"].is_object(),
                _ => false,
            })
        })
}
