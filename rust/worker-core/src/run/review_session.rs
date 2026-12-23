//! The reviewer's own session across review rounds.
//!
//! A review attempt whose command prints structured events records the session id its harness
//! announced (`review_session_id`, else `review_session_reason`). A later round that names that
//! run in `card.review_previous_run` continues the same session with the resume form of the leg
//! and records `resume: resumed`; where it cannot, it records `resume: unavailable` with the
//! reason and starts as a fresh seat. The id is read from stdout events only, never from a
//! prompt, stderr, the retained tail or text a model printed in plain output.

use super::{
    capture::Capture,
    record::{run_dir, RunRecord, Status},
    record_io::atomic_write_private,
};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, SystemTime},
};

#[cfg(test)]
mod tests;

/// How long a claim of a continuation whose run has no record yet stays valid.
const CLAIM_WAIT: Duration = Duration::from_secs(600);
const RESUMED: &str = "resumed";
const UNAVAILABLE: &str = "unavailable";

/// The session id one structured event announces; `None` for every other event.
pub fn session_id_from_event<'a>(
    harness: &str,
    event: &'a Value,
) -> Option<Result<&'a str, &'static str>> {
    let id = match harness {
        "codex" if event["type"] == "thread.started" => &event["thread_id"],
        "claude" if event["type"] == "system" && event["subtype"] == "init" => &event["session_id"],
        "agy" if event["event"] == "init" => &event["conversation_id"],
        _ => return None,
    };
    // The id becomes a command argument: nothing that could read as a flag or a path.
    Some(
        id.as_str()
            .filter(|id| {
                (1..=128).contains(&id.len())
                    && !id.starts_with('-')
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            })
            .ok_or("the harness announced an invalid session id"),
    )
}

/// What one review attempt's stdout says about its session.
pub(crate) struct SessionWitness {
    harness: String,
    structured: bool,
    /// The session this command was told to continue.
    expected: Option<String>,
    found: Option<String>,
    problem: Option<&'static str>,
    /// The last block ended inside a line: its rest is not an event of its own.
    mid_line: bool,
}

impl SessionWitness {
    pub(super) fn feed(&mut self, block: &str) {
        for piece in block.split_inclusive('\n') {
            if !self.mid_line && self.structured {
                self.line(piece.trim());
            }
            self.mid_line = !piece.ends_with('\n');
        }
    }

    fn line(&mut self, line: &str) {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            return;
        };
        match session_id_from_event(&self.harness, &event) {
            Some(Ok(id)) if self.found.as_deref().is_some_and(|found| found != id) => {
                self.problem = Some("the harness announced conflicting session ids");
            }
            Some(Ok(id)) => self.found = Some(id.to_owned()),
            Some(Err(problem)) => self.problem = Some(problem),
            None => {}
        }
    }

    pub(super) fn outcome(&self) -> (Result<String, &'static str>, Option<String>) {
        let id = match (&self.problem, self.structured, &self.found) {
            (Some(problem), _, _) => Err(*problem),
            (None, false, _) => Err("the review command prints no structured session events"),
            (None, true, Some(id)) => Ok(id.clone()),
            (None, true, None) => Err("no session id was announced"),
        };
        (id, self.expected.clone())
    }
}

/// The witness of a review attempt; `None` for every other run.
pub(super) fn witness(record: &RunRecord, args: &[OsString]) -> Option<SessionWitness> {
    if record.get("role").and_then(Value::as_str) != Some("review") {
        return None;
    }
    let harness = record
        .get("attempts")
        .and_then(Value::as_array)
        .and_then(|attempts| attempts.last())
        .and_then(|attempt| attempt["leg"]["harness"].as_str())
        .unwrap_or_default();
    let structured = match harness {
        "codex" => args.iter().any(|arg| arg == "--json"),
        "claude" | "agy" => args
            .windows(2)
            .any(|pair| pair[0] == "--output-format" && pair[1] == "stream-json"),
        _ => false,
    };
    // A fallthrough to another leg runs another command: it was told to continue nothing.
    let expected = record
        .get("resume_session_id")
        .and_then(Value::as_str)
        .filter(|id| args.iter().any(|arg| arg == *id));
    Some(SessionWitness {
        harness: harness.to_owned(),
        structured,
        expected: expected.map(str::to_owned),
        found: None,
        problem: None,
        mid_line: false,
    })
}

/// Store the attempt's session id. True when a resumed command did not continue the session it
/// was given: its answer is not the previous reviewer's and must not count as a verdict.
pub(super) fn settle(record: &mut RunRecord, capture: &Capture) -> bool {
    let Some((found, expected)) = capture.session() else {
        return false;
    };
    let (id, reason) = match &found {
        Ok(id) => (json!(id), Value::Null),
        Err(reason) => (Value::Null, json!(reason)),
    };
    record.set("review_session_id", id);
    record.set("review_session_reason", reason);
    let lost = expected
        .as_ref()
        .is_some_and(|expected| found.as_ref() != Ok(expected));
    if expected.is_none() && record.get("resume") == Some(&json!(RESUMED)) {
        record.set("resume", json!(UNAVAILABLE));
        record.set(
            "resume_reason",
            json!("this attempt started a fresh session"),
        );
    }
    // A quota refusal or a deadline already says why the attempt ended.
    if !lost || record.get("reason").is_some_and(|reason| !reason.is_null()) {
        return false;
    }
    record.set("resume", json!(UNAVAILABLE));
    record.set(
        "resume_reason",
        json!("the resumed command did not continue that session"),
    );
    record.set("reason", json!("review_session_mismatch"));
    true
}

/// The leg's command in its form that continues session `id`.
fn resume_argv(harness: &str, argv: &[String], id: &str) -> Result<Vec<String>, &'static str> {
    let program = argv
        .first()
        .and_then(|program| Path::new(program).file_stem());
    if program.and_then(|name| name.to_str()) != Some(harness) {
        return Err("the command does not start the harness itself");
    }
    let flag = |name: &str| argv.iter().position(|arg| arg == name);
    let (at, words) = match harness {
        "claude" => (flag("-p").map(|at| at + 1), ["--resume", id]),
        "agy" => (flag("-p"), ["--conversation", id]),
        // Exec-level flags stay in front of the subcommand and apply to the resumed turn.
        "codex" if argv.get(1).is_some_and(|arg| arg == "exec") => (
            argv.last()
                .filter(|last| *last == "-")
                .map(|_| argv.len() - 1),
            ["resume", id],
        ),
        _ => return Err("the leg has no resume form"),
    };
    let mut resumed = argv.to_vec();
    let at = at.ok_or("the command has no place for the resume form")?;
    resumed.splice(at..at, words.map(str::to_owned));
    Ok(resumed)
}

/// One continuation of a previous round at a time: two would interleave one transcript.
fn claim(state: &Path, previous: &str, run_id: &str) -> Result<(), &'static str> {
    const BUSY: &str = "another round is continuing that session";
    const UNCLAIMED: &str = "the continuation could not be claimed";
    let dir = run_dir(state, previous).map_err(|_| UNCLAIMED)?;
    let _lock = crate::lockfile::lock_for(&dir.join("continuation.lock"), Duration::from_secs(2))
        .map_err(|_| UNCLAIMED)?;
    let path = dir.join("continued-by");
    if let Some(holder) = std::fs::read_to_string(&path)
        .ok()
        .filter(|holder| holder != run_id)
    {
        let ended = match RunRecord::read(state, &holder) {
            Ok(record) => record.status().is_some_and(Status::is_terminal),
            // No record: a spawn that is on its way, or one that failed before it wrote one.
            Err(_) => std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| SystemTime::now().duration_since(at).ok())
                .is_some_and(|age| age >= CLAIM_WAIT),
        };
        if !ended {
            return Err(BUSY);
        }
    }
    atomic_write_private(&path, run_id.as_bytes()).map_err(|_| UNCLAIMED)
}

/// The session of `previous`, when this request is the next round of the same reviewer.
fn previous_session(
    state: &Path,
    previous: &str,
    host: &str,
    leg: &Value,
    base: &Value,
) -> Result<String, &'static str> {
    let record =
        RunRecord::read(state, previous).map_err(|_| "no record of the previous review")?;
    let field = |key: &str| record.get(key).unwrap_or(&Value::Null);
    if field("role") != "review" {
        return Err("the previous run is not a review");
    }
    if !record.status().is_some_and(Status::is_terminal) {
        return Err("the previous review is still running");
    }
    if !base["review_group"].is_null() || !field("review_group").is_null() {
        return Err("part reviews are not continued");
    }
    let ran = &field("attempts")
        .as_array()
        .and_then(|attempts| attempts.last())
        .map_or(Value::Null, |attempt| attempt["leg"].clone());
    if ["harness", "family", "model"]
        .iter()
        .any(|key| ran[*key] != leg[*key])
    {
        return Err("another reviewer ran the previous round");
    }
    if field("host") != host {
        return Err("the previous round ran on another host");
    }
    if field("cwd") != &base["cwd"] {
        return Err("the previous round reviewed another repository");
    }
    // The resolved base of this request: only then is what it sends the delta of that session.
    if !field("head_sha").is_string() || field("head_sha") != &base["review_base"] {
        return Err("the request is not the delta from the previously reviewed head");
    }
    field("review_session_id")
        .as_str()
        .map(str::to_owned)
        .ok_or("the previous review recorded no session id")
}

/// Rewrite the command of a review request that names its previous round. `run_id` is `None` for
/// a dry run, which claims nothing.
pub fn continue_round(
    state: &Path,
    run_id: Option<&str>,
    host: &str,
    card: &Value,
    leg: &Value,
    argv: &mut Vec<String>,
    base: &mut Value,
) {
    let Some(previous) = card["review_previous_run"].as_str() else {
        return;
    };
    let harness = leg["harness"].as_str().unwrap_or_default();
    let resumed = if matches!(harness, "claude" | "codex" | "agy") {
        previous_session(state, previous, host, leg, base).and_then(|id| {
            let command = resume_argv(harness, argv, &id)?;
            run_id.map_or(Ok(()), |run_id| claim(state, previous, run_id))?;
            *argv = command;
            Ok(id)
        })
    } else {
        Err("the leg has no resume form")
    };
    base["review_previous_run"] = json!(previous);
    match resumed {
        Ok(id) => {
            base["resume"] = json!(RESUMED);
            base["resume_session_id"] = json!(id);
        }
        Err(reason) => {
            base["resume"] = json!(UNAVAILABLE);
            base["resume_reason"] = json!(reason);
        }
    }
}
