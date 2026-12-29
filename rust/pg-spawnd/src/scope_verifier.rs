//! Verify writer scope on the built-in adapter's Keeper connection.
use crate::lane_keeper::scope_claim;
use chrono::{DateTime, FixedOffset, Utc};
use pg_worker_core::host_command;
use pg_worker_core::run::record::valid_run_id;
use serde_json::{json, Value};
use std::{
    io::{self, Read, Seek, Write},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

pub const VERB: &str = "verify-writer-scope";
pub const WORKER: &str = "--worker";
const BUDGET: Duration = Duration::from_secs(30);
const INPUT_CHARS: usize = 131_073;
const INPUT_ERROR: &str = "scope verification needs the writer parent and item keys";

/// Keep the legacy admission decision for native callers.
pub fn verify_legacy(parent: &str, items: &[String]) -> Result<(), String> {
    let deadline = Instant::now() + BUDGET;
    let output = (|| {
        let mut input = tempfile::tempfile()?;
        serde_json::to_writer(&mut input, &json!({"parent":parent,"items":items}))?;
        input.rewind()?;
        supervise(input.into(), deadline)
    })()
    .map_err(|error: io::Error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
}

fn verify<'a>(
    parent: &str,
    items: impl IntoIterator<Item = &'a str>,
    evidence: bool,
) -> Result<Value, String> {
    let deadline = Instant::now() + BUDGET;
    let mut grants = Vec::new();
    for key in items {
        let row = scope_claim(key, deadline)?;
        if row["state"] != "claimed" || row["claimed_by"] != parent {
            return Err(format!("{key} is not claimed by the native writer parent"));
        }
        if evidence {
            grants.push(grant(key, parent, &row)?);
        }
    }
    if !evidence {
        return Ok(json!({"ok":true}));
    }
    let accepted = Utc::now();
    let grants = grants
        .into_iter()
        .map(|(row, until)| {
            if until <= accepted {
                return Err(format!(
                    "{} claim expired during scope verification",
                    row["key"]
                ));
            }
            Ok(row)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"ok":true,"evidence_version":1,"grants":grants}))
}

fn grant(key: &str, parent: &str, row: &Value) -> Result<(Value, DateTime<FixedOffset>), String> {
    let epoch = row["epoch"].as_u64().unwrap_or_default();
    let error = || format!("{key} has no verified current claim binding");
    if row["key"] != key || epoch == 0 || row["claim_binding_epoch"].as_u64() != Some(epoch) {
        return Err(error());
    }
    let until = row["lease_until"]
        .as_str()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .filter(|until| *until > Utc::now())
        .ok_or_else(error)?;
    let binding = match row.get("claim_run_id") {
        Some(run) => {
            let run_id = run
                .as_str()
                .filter(|id| valid_run_id(id))
                .ok_or_else(error)?;
            json!({"kind":"bound","run_id":run_id})
        }
        None => json!({"kind":"unbound"}),
    };
    Ok((
        json!({"key":key,"claimed_by":parent,"epoch":epoch,"binding":binding}),
        until,
    ))
}

fn request(input: impl Read) -> Result<Value, String> {
    let mut text = String::new();
    input
        .take((4 * INPUT_CHARS) as u64)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if let Some((end, _)) = text.char_indices().nth(INPUT_CHARS) {
        text.truncate(end);
    }
    let request: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let parent = request["parent"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or(INPUT_ERROR)?;
    let items = request["items"]
        .as_array()
        .filter(|items| (1..=50).contains(&items.len()))
        .ok_or(INPUT_ERROR)?;
    let items = items
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|key| !key.is_empty())
                .ok_or(INPUT_ERROR)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let evidence = match request.get("evidence_version") {
        None => false,
        Some(version) if version.as_u64() == Some(1) => true,
        Some(_) => return Err("unsupported scope evidence version".into()),
    };
    verify(parent, items, evidence)
}

fn supervise(input: Stdio, deadline: Instant) -> io::Result<Output> {
    let mut worker = Command::new(std::env::current_exe()?);
    worker.args([VERB, WORKER]).stdin(input);
    host_command::capture_with_stdin(&mut worker, deadline)
}

/// Serve the public stdin/stdout protocol under a deadline covering the full worker.
pub fn run(mut output: impl Write, mut errors: impl Write) -> i32 {
    let result = supervise(Stdio::inherit(), Instant::now() + BUDGET).and_then(|reply| {
        output.write_all(&reply.stdout)?;
        errors.write_all(&reply.stderr)?;
        Ok(reply.status.code().unwrap_or(2))
    });
    match result {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(errors, "{error}");
            2
        }
    }
}

/// Handle one request in the isolated verifier process.
pub fn run_worker(input: impl Read, mut output: impl Write, mut errors: impl Write) -> i32 {
    match request(input).and_then(|reply| writeln!(output, "{reply}").map_err(|e| e.to_string())) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(errors, "{error}");
            2
        }
    }
}
