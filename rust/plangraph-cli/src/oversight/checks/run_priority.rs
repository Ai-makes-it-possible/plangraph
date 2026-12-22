//! Report processes of running runs that stand above agent priority (D-7489). Run records are
//! the only source: a finding names the record's run, and a process outside one is not listed.

use super::{Context, Observation};

pub(super) const ID: &str = "run.priority";

/// Judge every running run of the spawner state.
#[cfg(target_os = "linux")]
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    linux::observe(ctx)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn evaluate(_: &Context<'_>) -> Result<Observation, String> {
    Ok(Observation {
        signals: Vec::new(),
        data: serde_json::Value::Null,
        complete: true,
        blind: None,
    })
}

#[cfg(target_os = "linux")]
mod linux {
    use super::super::{operational, Context, Observation};
    use crate::oversight::finding::{Severity, Signal};
    use pg_worker_core::{
        priority::{io_lowered, Class},
        run::group_unix::parse_stat,
    };
    use serde_json::{json, Value};
    use std::{
        collections::{BTreeMap, BTreeSet},
        ffi::c_long,
        path::Path,
    };

    /// One `ps` row.
    struct Process {
        parent: u32,
        nice: i32,
        command: String,
    }

    /// Parse `pid ppid ni comm`; the command may hold spaces, a realtime task shows no nice.
    fn parse(line: &str) -> Option<(u32, Process)> {
        let mut fields = line.split_whitespace();
        let pid = fields.next()?.parse().ok()?;
        let parent = fields.next()?.parse().ok()?;
        let nice = fields.next()?.parse().unwrap_or(-20);
        let command = fields.collect::<Vec<_>>().join(" ");
        Some((
            pid,
            Process {
                parent,
                nice,
                command,
            },
        ))
    }

    /// The process a running record names and its start time. A fleet session is interactive.
    fn identity(record: &Value) -> Option<(u32, u64)> {
        let (pid, start) = match record["run_kind"].as_str() {
            Some("fleet-session") => return None,
            Some("external-harness") => (
                &record["external_child"]["pid"],
                &record["external_child"]["start"],
            ),
            _ => (&record["pid"], &record["pid_start"]),
        };
        Some((u32::try_from(pid.as_u64()?).ok()?, start.as_u64()?))
    }

    /// Whether `pid` is still the process the record names.
    fn started_at(ctx: &Context<'_>, pid: u32, start: u64) -> bool {
        let path = format!("/proc/{pid}/stat");
        ctx.probe
            .file_chunk(Path::new(&path), None, 0)
            .ok()
            .flatten()
            .and_then(|file| parse_stat(&String::from_utf8_lossy(&file.bytes)))
            .is_some_and(|(_, _, found)| found == start)
    }

    fn io_name(value: c_long) -> String {
        let class = ["none", "realtime", "best-effort", "idle"]
            .get((value >> 13) as usize)
            .unwrap_or(&"unknown");
        format!("{class} {}", value & 7)
    }

    /// The processes of the tree under `root` that stand above agent priority.
    fn above(
        ctx: &Context<'_>,
        root: u32,
        processes: &BTreeMap<u32, Process>,
    ) -> Vec<(u32, String, Value)> {
        let mut found = Vec::new();
        let mut seen = BTreeSet::new();
        let mut next = vec![root];
        while let Some(pid) = next.pop() {
            let Some(process) = processes.get(&pid).filter(|_| seen.insert(pid)) else {
                continue;
            };
            next.extend(
                processes
                    .iter()
                    .filter(|(_, child)| child.parent == pid)
                    .map(|(child, _)| *child),
            );
            let io = ctx.probe.io_priority(pid);
            if process.nice >= Class::AGENT.nice && io.is_none_or(io_lowered) {
                continue;
            }
            let io = io.map_or_else(|| "unreadable".into(), io_name);
            let text = format!(
                "{} (pid {pid}, nice {}, io {io})",
                process.command, process.nice
            );
            let evidence =
                json!({"pid": pid, "command": process.command, "nice": process.nice, "io": io});
            found.push((pid, text, evidence));
        }
        found.sort_by_key(|(pid, ..)| *pid);
        found
    }

    /// Report one finding per running run with a process above agent priority.
    pub(super) fn observe(ctx: &Context<'_>) -> Result<Observation, String> {
        let state = operational::sources::spawn_state(ctx, Some("PLANGRAPH_STATE_DIR"));
        let root = state.join("runs");
        // A host that never ran anything has no record folder.
        let (records, blind) = if root.try_exists().map_err(|error| error.to_string())? {
            operational::sources::read_runs(&root)?
        } else {
            (Vec::new(), None)
        };
        let mut processes = BTreeMap::new();
        ctx.probe
            .lines("ps", &["-eo", "pid=,ppid=,ni=,comm="], &mut |line| {
                processes.extend(parse(line));
                Ok(())
            })?;
        let mut signals = Vec::new();
        for record in records
            .iter()
            .filter(|record| record["status"] == "running")
        {
            let (Some(run), Some((pid, start))) = (record["run_id"].as_str(), identity(record))
            else {
                continue;
            };
            if !started_at(ctx, pid, start) {
                continue;
            }
            let found = above(ctx, pid, &processes);
            if found.is_empty() {
                continue;
            }
            let listed: Vec<_> = found.iter().map(|(_, text, _)| text.as_str()).collect();
            let mut signal = Signal::new(
                run,
                Severity::Warn,
                &format!(
                    "run {run} stands above agent priority: {}",
                    listed.join(", ")
                ),
            );
            let evidence: Vec<_> = found.iter().map(|(_, _, value)| value).collect();
            signal.evidence = json!({"run": run, "processes": evidence});
            signals.push(signal);
        }
        Ok(Observation {
            signals,
            data: Value::Null,
            complete: blind.is_none(),
            blind,
        })
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "run_priority_tests.rs"]
mod tests;
