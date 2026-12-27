//! Fence delayed delivery and recover the exact run from the target's own state.
use super::{super::live, lock_receipt, receipts, write_receipt};
use pg_worker_core::{
    host_command,
    hosts::HostEntry,
    run::{
        record::{run_dir, valid_run_id},
        record_file::{read_json, ReadError, MAX_RECORD_BYTES},
        record_io::ensure_private_dir,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const ATTEMPT_ENV: &str = "PLANGRAPH_DISPATCH_ATTEMPT";

/// Only a fenced attempt, or a durable run, can resolve a delivery failure.
#[derive(Deserialize, Serialize)]
pub(super) enum Answer {
    Absent,
    Run(Value),
    Uncertain,
}

/// Start or reconcile a dispatch in this host's authoritative run inventory.
pub(in crate::place) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let [operation, attempt, argv @ ..] = args else {
        return Err("missing target dispatch attempt".into());
    };
    if !valid_run_id(attempt) {
        return Err("invalid target dispatch attempt".into());
    }
    let registry = live::placement_registry()?;
    let local = registry.self_host();
    let state = if local.state_dir.is_empty() {
        live::run_state(&registry)?
    } else {
        local.state_dir.as_str().into()
    };
    if operation == "status" && !state.is_dir() {
        return Err("target run inventory unavailable".into());
    }
    let path = state
        .join("placement/received")
        .join(format!("{attempt}.json"));
    ensure_private_dir(path.parent().expect("dispatch directory"))
        .map_err(|error| error.to_string())?;
    let _lock = lock_receipt(&path)?;
    let saved = read_json(&path);
    match (operation.as_str(), argv) {
        ("status", []) => {
            let answer = match saved {
                Err(ReadError::Missing) => match published_run(&state, attempt) {
                    Ok(None) => {
                        // Write before answering so a delayed SSH command cannot enter later.
                        write_receipt(&path, &json!({"fenced": true}))?;
                        Answer::Absent
                    }
                    Ok(Some(run)) => {
                        write_receipt(&path, &json!({"entered": true}))?;
                        receipts::with_group(&state, run).map_or(Answer::Uncertain, Answer::Run)
                    }
                    Err(_) => Answer::Uncertain,
                },
                Ok(saved) if saved["fenced"] == true => Answer::Absent,
                Ok(saved) => find_run(&state, attempt, &saved),
                Err(ReadError::Invalid) => Answer::Uncertain,
            };
            live::print_json(out, &(registry.self_host().id.as_str(), answer))
        }
        ("start", [program, args @ ..]) if matches!(saved, Err(ReadError::Missing)) => {
            write_receipt(&path, &json!({"entered": true}))?;
            let child = Command::new(program)
                .args(args)
                .env(ATTEMPT_ENV, attempt)
                .stdout(Stdio::piped())
                .spawn();
            let child = match child {
                Ok(child) => child,
                Err(error) => {
                    write_receipt(&path, &json!({"fenced": true}))?;
                    return Err(error.to_string());
                }
            };
            let result = child
                .wait_with_output()
                .map_err(|error| error.to_string())?;
            if let Ok(receipt) = serde_json::from_slice::<Value>(&result.stdout) {
                let saved = if receipt["status"] == "refused" {
                    json!({"fenced": true})
                } else {
                    let run_id = receipt["run_id"]
                        .as_str()
                        .or_else(|| receipt["seats"][0]["run_id"].as_str());
                    json!({"run_id": run_id, "seat_group": receipt["seat_group"]})
                };
                write_receipt(&path, &saved)?;
            }
            out.write_all(&result.stdout)
                .map_err(|error| error.to_string())
        }
        ("start", _) => Err("target dispatch attempt already entered or fenced".into()),
        _ => Err("invalid target dispatch operation".into()),
    }
}

/// Prefer the exact acknowledged run and otherwise look for its forwarded marker.
fn find_run(state: &Path, attempt: &str, saved: &Value) -> Answer {
    let read_run = |id: &str| {
        let path = run_dir(state, id).ok()?.join("record.json");
        let record = crate::records::read_local_record_at(state, &path).ok()?;
        (record["run_id"] == id).then_some(record)
    };
    if saved["seat_group"].is_string() {
        return receipts::replay(state, saved).map_or(Answer::Uncertain, Answer::Run);
    }
    let record = saved["run_id"]
        .as_str()
        .and_then(read_run)
        .or_else(|| published_run(state, attempt).ok().flatten());
    record
        .and_then(|record| receipts::with_group(state, record))
        .map_or(Answer::Uncertain, Answer::Run)
}

/// A missing target claim is only usable with a readable, attempt-free inventory.
fn published_run(state: &Path, attempt: &str) -> io::Result<Option<Value>> {
    for path in crate::records::ownership_paths(state)? {
        match read_json(&path?) {
            Ok(record) if record["placement"]["dispatch_attempt"] == attempt => {
                return Ok(Some(record));
            }
            Ok(_) | Err(ReadError::Missing) => {}
            Err(ReadError::Invalid) => {
                return Err(io::Error::other("unreadable target run record"))
            }
        }
    }
    Ok(None)
}

/// Ask the selected host to fence an unseen attempt or report its current run.
pub(super) fn query(host: &HostEntry, attempt: &str) -> Option<Answer> {
    if !valid_run_id(attempt) {
        return None;
    }
    let mut command = host_command::ssh(&host.ssh_route()?).ok()?;
    if let Some(distro) = host.wsl_distro.as_deref() {
        command
            .args(host_command::wsl_exec(distro, host.env.get("PATH").map(String::as_str)).ok()?);
    } else {
        command.arg(r#"PATH="$HOME/.local/bin:$PATH""#);
    }
    command.args([
        "timeout",
        "4s",
        "pg-spawnd",
        "place",
        "--managed-target",
        "status",
        attempt,
    ]);
    let output = host_command::capture_with_stdout_limit(
        &mut command,
        Duration::from_secs(5),
        MAX_RECORD_BYTES as usize,
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let (id, answer): (String, Answer) = serde_json::from_slice(&output.stdout).ok()?;
    (id == host.id).then_some(answer)
}
