//! The session list of one computer and which of its rows are live, for the children check.

use super::{hosts::Hosts, Places};
use pg_worker_core::{host_command, session_live};
use serde_json::Value;
use std::{collections::HashMap, fs, io, path::PathBuf, process::Command, time::Duration};

/// Separates the parts of another computer's session listing.
const PART: &str = "@@plangraph@@";

/// The session rows of one computer and how each is judged live.
pub(super) struct Listing {
    rows: Vec<Value>,
    workers: Value,
    /// Start times by pid; None where this platform cannot read them.
    started: Option<HashMap<i64, String>>,
}

impl Listing {
    pub fn row(&self, name: &str, session_id: Option<&str>) -> Option<&Value> {
        self.rows.iter().find(|row| {
            row["name"].as_str().is_some_and(|found| {
                found
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            }) || session_id.is_some_and(|id| row["sessionId"] == id)
        })
    }

    pub fn is_live(&self, row: &Value) -> bool {
        match &self.started {
            Some(started) => {
                session_live::row_is_live(row, &self.workers, &|pid| started.get(&pid).cloned())
            }
            None => !matches!(row["state"].as_str(), Some("done" | "stopped" | "exited")),
        }
    }
}

fn parse_rows(text: &str) -> Option<Vec<Value>> {
    serde_json::from_str::<Value>(text.trim())
        .ok()?
        .as_array()
        .cloned()
}

/// The worker map of a daemon roster; None when the text is not a roster. A computer without
/// one (`text` empty) runs no daemon.
fn workers_of(text: &str) -> Option<Value> {
    if text.trim().is_empty() {
        return Some(Value::Object(Default::default()));
    }
    serde_json::from_str::<Value>(text.trim())
        .ok()?
        .get_mut("workers")
        .filter(|workers| workers.is_object())
        .map(Value::take)
}

/// The start time of a process that still runs.
fn running_start(stat: &str) -> Option<String> {
    session_live::start_time_of(stat).filter(|_| !session_live::exited_stat(stat))
}

/// This computer's sessions; None when they cannot be listed or the roster that proves them
/// cannot be read.
pub(super) fn local(places: &Places, hosts: &Hosts) -> Option<Listing> {
    let output = host_command::capture(
        Command::new("claude").args(["agents", "--json"]),
        Duration::from_secs(30).min(hosts.remaining()),
    )
    .ok()
    .filter(|output| output.status.success())?;
    let rows = parse_rows(&String::from_utf8_lossy(&output.stdout))?;
    let roster = std::env::var_os("CLAUDE_DAEMON_ROSTER")
        .map_or_else(|| places.claude.join("daemon/roster.json"), PathBuf::from);
    let workers = match fs::read_to_string(roster) {
        Ok(text) => workers_of(&text)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => workers_of("")?,
        Err(_) => return None,
    };
    let started = cfg!(target_os = "linux").then(|| {
        workers
            .as_object()
            .into_iter()
            .flat_map(|map| map.values())
            .chain(&rows)
            .filter_map(|entry| entry["pid"].as_i64())
            .filter_map(|pid| {
                let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                running_start(&stat).map(|start| (pid, start))
            })
            .collect()
    });
    Some(Listing {
        rows,
        workers,
        started,
    })
}

/// Another computer's sessions; None when it does not answer.
pub(super) fn remote(host: &str, hosts: &Hosts) -> Option<Listing> {
    let script = format!(
        r#"export PATH="$HOME/.local/bin:$PATH"
rows=$(claude agents --json) || exit 9
printf '%s\n{PART}\n' "$rows"
r="${{CLAUDE_DAEMON_ROSTER:-${{CLAUDE_CONFIG_DIR:-$HOME/.claude}}/daemon/roster.json}}"
if [ -e "$r" ]; then cat "$r" || exit 9; fi
printf '\n{PART}\n'
if [ -d /proc/self ]; then echo proc; cat /proc/[0-9]*/stat 2>/dev/null; else echo noproc; fi
printf '\n{PART}\nend\n'
"#
    );
    let answer = hosts.ask(host, &script)?;
    let parts: Vec<&str> = answer.split(&format!("\n{PART}\n")).collect();
    let [rows, roster, stats, end] = parts.as_slice() else {
        return None;
    };
    (end.trim() == "end").then_some(())?;
    let started = stats.trim_start().starts_with("proc").then(|| {
        stats
            .lines()
            .filter_map(|line| {
                let pid = line.split_whitespace().next()?.parse().ok()?;
                running_start(line).map(|start| (pid, start))
            })
            .collect()
    });
    Some(Listing {
        rows: parse_rows(rows)?,
        workers: workers_of(roster)?,
        started,
    })
}
