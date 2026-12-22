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

    /// One reading of a process.
    #[derive(Clone, Copy)]
    enum Reading {
        /// Its state and start time.
        There(char, u64),
        /// Its file does not exist.
        Gone,
        Unreadable,
    }

    fn read(ctx: &Context<'_>, pid: u32) -> Reading {
        let path = format!("/proc/{pid}/stat");
        match ctx.probe.file_chunk(Path::new(&path), None, 0) {
            Ok(None) => Reading::Gone,
            Ok(Some(file)) => parse_stat(&String::from_utf8_lossy(&file.bytes))
                .map_or(Reading::Unreadable, |(state, _, start)| {
                    Reading::There(state, start)
                }),
            Err(_) => Reading::Unreadable,
        }
    }

    /// Whether a reading shows that the process that started at `start` has ended.
    fn ended(reading: Reading, start: u64) -> bool {
        match reading {
            Reading::There(state, found) => found != start || matches!(state, 'Z' | 'X'),
            Reading::Gone => true,
            Reading::Unreadable => false,
        }
    }

    /// Each member that is there, with its start time as it is listed.
    fn listed(
        ctx: &Context<'_>,
        pids: Vec<u32>,
        run: &str,
        unread: &mut BTreeSet<String>,
    ) -> Vec<(u32, u64)> {
        let mut members = Vec::new();
        for pid in pids {
            match read(ctx, pid) {
                Reading::There(_, start) => members.push((pid, start)),
                Reading::Gone => {}
                Reading::Unreadable => {
                    unread.insert(format!("process of run {run} not read"));
                }
            }
        }
        members.sort_unstable();
        members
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

    /// The members above agent priority. One that ended or whose PID another process took is
    /// left out; one that cannot be read is named in `unread`.
    fn above(
        ctx: &Context<'_>,
        members: &[(u32, u64)],
        processes: &BTreeMap<u32, Process>,
        run: &str,
        unread: &mut BTreeSet<String>,
    ) -> Vec<(String, Value)> {
        let mut found = Vec::new();
        for &(pid, start) in members {
            let io = ctx.probe.io_priority(pid);
            // Read again after `ps` and the I/O priority: they spoke of this member only if
            // it still lives with the start time it was listed with.
            let now = read(ctx, pid);
            if ended(now, start) {
                continue;
            }
            let (Reading::There(..), Some(process)) = (now, processes.get(&pid)) else {
                unread.insert(format!("process of run {run} not read"));
                continue;
            };
            let Some(io) = io else {
                unread.insert(format!("I/O priority of run {run} not read"));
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
        let mut unread: BTreeSet<String> = blind.into_iter().collect();
        let mut runs = Vec::new();
        for record in records
            .iter()
            .filter(|record| record["status"] == "running")
        {
            let (Some(run), Some((pid, start))) = (record["run_id"].as_str(), identity(record))
            else {
                continue;
            };
            match read(ctx, pid) {
                Reading::There(_, found) if found == start => {}
                Reading::Unreadable => {
                    unread.insert(format!("process of run {run} not read"));
                    continue;
                }
                _ => continue,
            }
            // A cgroup's members are listed and read before `ps`.
            let members = match record["proc"]["group"].as_str().map(Path::new) {
                None => None,
                Some(group) => match (
                    scope_members(group),
                    group.join("cgroup.procs").try_exists(),
                ) {
                    (Ok(pids), Ok(true)) => Some(listed(ctx, pids, run, &mut unread)),
                    // The group went with its leader: the run is finished.
                    (Ok(_), Ok(false)) if ended(read(ctx, pid), start) => continue,
                    _ => {
                        unread.insert(format!("cgroup of run {run} not read"));
                        continue;
                    }
                },
            };
            runs.push((run, pid, start, members));
        }
        let mut processes = BTreeMap::new();
        ctx.probe
            .lines("ps", &["-eo", "pid=,ppid=,ni=,comm="], &mut |line| {
                processes.extend(parse(line));
                Ok(())
            })?;
        let mut signals = Vec::new();
        for (run, pid, start, members) in runs {
            let members = match members {
                Some(members) => members,
                // The tree of a leader that ended may belong to another process with its PID.
                None if ended(read(ctx, pid), start) => continue,
                None => listed(ctx, tree(pid, &processes), run, &mut unread),
            };
            let found = above(ctx, &members, &processes, run, &mut unread);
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
        let unread: Vec<_> = unread.into_iter().collect();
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
