//! Read ordered completion evidence from the user manager's journal.
use super::{invocation, output, Boundary, FAILED, STARTED, SUCCEEDED};
use serde_json::Value;
use std::{path::Path, process::Command, time::Instant};

/// A matched journal transition after dispatch, ordered independently of the current state.
#[derive(Debug)]
pub(super) struct Event {
    stamp: u64,
    pub(super) id: String,
    pub(super) kind: String,
}

/// Read journal results for the same unit and boot after the recorded boundary.
pub(super) fn events(
    repo: &Path,
    deadline: Instant,
    boundary: &Boundary,
) -> Result<Vec<Event>, &'static str> {
    let since = format!(
        "--since=@{}.{:06}",
        boundary.since_us / 1_000_000,
        boundary.since_us % 1_000_000
    );
    let reply = output(
        repo,
        deadline,
        Command::new("journalctl").args([
            "--user",
            "--boot",
            "--quiet",
            "--no-pager",
            "--output=json",
            &since,
            "_COMM=systemd",
            &format!("USER_UNIT={}", boundary.unit),
            &format!("MESSAGE_ID={FAILED}"),
            &format!("MESSAGE_ID={SUCCEEDED}"),
            &format!("MESSAGE_ID={STARTED}"),
        ]),
    )?;
    if !reply.status.success() {
        return Err("manager completion journal unavailable");
    }
    let source = std::str::from_utf8(&reply.stdout).map_err(|_| "invalid completion journal")?;
    let mut entries = Vec::new();
    for line in source.lines().filter(|line| !line.is_empty()) {
        let value: Value = serde_json::from_str(line).map_err(|_| "invalid completion journal")?;
        if value["USER_UNIT"].as_str() != Some(&boundary.unit) {
            continue;
        }
        let Some(stamp) = value["__REALTIME_TIMESTAMP"]
            .as_str()
            .and_then(|stamp| stamp.parse().ok())
        else {
            continue;
        };
        if stamp < boundary.since_us {
            continue;
        }
        let id = value["USER_INVOCATION_ID"]
            .as_str()
            .or(value["INVOCATION_ID"].as_str())
            .and_then(invocation)
            .or_else(|| {
                (!boundary.unit.ends_with(".service")
                    && value["JOB_TYPE"] == "start"
                    && value["JOB_RESULT"] == "done")
                    .then(|| {
                        value["JOB_ID"]
                            .as_str()?
                            .parse::<u64>()
                            .ok()
                            .map(|id| format!("job-{id}"))
                    })
                    .flatten()
            });
        let Some(id) = id.filter(|id| Some(id) != boundary.before.as_ref()) else {
            continue;
        };
        let Some(kind) = value["MESSAGE_ID"].as_str() else {
            continue;
        };
        entries.push(Event {
            stamp,
            id,
            kind: kind.to_owned(),
        });
    }
    entries.sort_by_key(|entry| entry.stamp);
    Ok(entries)
}
