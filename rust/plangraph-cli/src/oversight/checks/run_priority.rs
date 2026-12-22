//! Report processes of running runs that stand above agent priority (D-7489). Run records are
//! the only source: a finding names the record's run, and a process outside one is not listed.
//! A pass that could not read a run completely neither raises nor clears a finding.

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
        run::group_unix::{parse_stat, scope_members},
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

    /// The state and start time of `pid`; `None` once it is gone.
    fn stat_of(ctx: &Context<'_>, pid: u32) -> Option<(char, u64)> {
        let path = format!("/proc/{pid}/stat");
        let file = ctx.probe.file_chunk(Path::new(&path), None, 0).ok()??;
        let (state, _, start) = parse_stat(&String::from_utf8_lossy(&file.bytes))?;
        Some((state, start))
    }

    /// The processes under `root` by parent ids, for a record that names no cgroup.
    fn tree(root: u32, processes: &BTreeMap<u32, Process>) -> Vec<u32> {
        let mut seen = BTreeSet::new();
        let mut next = vec![root];
        while let Some(pid) = next.pop() {
            if seen.insert(pid) {
                next.extend(
                    processes
                        .iter()
                        .filter(|(_, child)| child.parent == pid)
                        .map(|(child, _)| *child),
                );
            }
        }
        seen.into_iter().collect()
    }

    fn io_name(value: c_long) -> String {
        let class = ["none", "realtime", "best-effort", "idle"]
            .get((value >> 13) as usize)
            .unwrap_or(&"unknown");
        format!("{class} {}", value & 7)
    }

    /// The members above agent priority, and whether every live one's I/O priority was read.
    /// A member that ended since it was listed is left out.
    fn above(
        ctx: &Context<'_>,
        members: &[u32],
        processes: &BTreeMap<u32, Process>,
    ) -> (Vec<(String, Value)>, bool) {
        let mut found = Vec::new();
        let mut read = true;
        for &pid in members {
            let Some(process) = processes.get(&pid) else {
                continue;
            };
            let Some(io) = ctx.probe.io_priority(pid) else {
                read &= stat_of(ctx, pid).is_none_or(|(state, _)| matches!(state, 'Z' | 'X'));
                continue;
            };
            if process.nice >= Class::AGENT.nice && io_lowered(io) {
                continue;
            }
            let io = io_name(io);
            let text = format!(
                "{} (pid {pid}, nice {}, io {io})",
                process.command, process.nice
            );
            let evidence =
                json!({"pid": pid, "command": process.command, "nice": process.nice, "io": io});
            found.push((text, evidence));
        }
        (found, read)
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
        let mut unread: Vec<String> = blind.into_iter().collect();
        // Cgroups are listed before `ps`, so a member missing from its rows has ended.
        let mut runs = Vec::new();
        for record in records
            .iter()
            .filter(|record| record["status"] == "running")
        {
            let (Some(run), Some((pid, start))) = (record["run_id"].as_str(), identity(record))
            else {
                continue;
            };
            if stat_of(ctx, pid).is_none_or(|(_, found)| found != start) {
                continue;
            }
            match record["proc"]["group"]
                .as_str()
                .map(|group| scope_members(Path::new(group)))
            {
                Some(Err(_)) => unread.push(format!("cgroup of run {run} not read")),
                members => runs.push((run, pid, members.and_then(Result::ok))),
            }
        }
        let mut processes = BTreeMap::new();
        ctx.probe
            .lines("ps", &["-eo", "pid=,ppid=,ni=,comm="], &mut |line| {
                processes.extend(parse(line));
                Ok(())
            })?;
        let mut signals = Vec::new();
        for (run, pid, members) in runs {
            let mut members = members.unwrap_or_else(|| tree(pid, &processes));
            members.sort_unstable();
            let (found, read) = above(ctx, &members, &processes);
            if !read {
                unread.push(format!("I/O priority of run {run} not read"));
            }
            if found.is_empty() {
                continue;
            }
            let listed: Vec<_> = found.iter().map(|(text, _)| text.as_str()).collect();
            let mut signal = Signal::new(
                run,
                Severity::Warn,
                &format!(
                    "run {run} stands above agent priority: {}",
                    listed.join(", ")
                ),
            );
            let evidence: Vec<_> = found.iter().map(|(_, value)| value).collect();
            signal.evidence = json!({"run": run, "processes": evidence});
            signals.push(signal);
        }
        // The inbox raises whatever a pass carries, so an incomplete one carries nothing.
        if !unread.is_empty() {
            signals.clear();
        }
        Ok(Observation {
            signals,
            data: Value::Null,
            complete: unread.is_empty(),
            blind: (!unread.is_empty()).then(|| unread.join("; ")),
        })
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "run_priority_tests.rs"]
mod tests;
