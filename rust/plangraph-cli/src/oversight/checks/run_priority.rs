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
        collections::BTreeSet,
        ffi::{c_int, c_long},
        path::Path,
    };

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

    /// What one `/proc/<pid>/stat` line says, all of one process.
    struct Line {
        state: char,
        parent: u32,
        nice: i32,
        start: u64,
        command: String,
    }

    fn parse(stat: &str) -> Option<Line> {
        let (state, _, start) = parse_stat(stat)?;
        let (head, fields) = stat.rsplit_once(')')?;
        let mut fields = fields.split_whitespace();
        // Fields 4, 19 and 41 of the line; the state after the name is field 3.
        let parent = fields.nth(1)?.parse().ok()?;
        let nice = fields.nth(14)?.parse().ok()?;
        let policy: c_int = fields.nth(21)?.parse().ok()?;
        // A realtime or deadline task's nice value does not count: it is listed as -20.
        let realtime = [libc::SCHED_FIFO, libc::SCHED_RR, libc::SCHED_DEADLINE].contains(&policy);
        Some(Line {
            state,
            parent,
            nice: if realtime { -20 } else { nice },
            start,
            command: head.split_once('(')?.1.to_owned(),
        })
    }

    /// One reading of a process.
    enum Reading {
        There(Line),
        /// Its file does not exist, or it ended while the file was read.
        Gone,
        Unreadable,
    }

    fn read(ctx: &Context<'_>, pid: u32) -> Reading {
        let path = format!("/proc/{pid}/stat");
        match ctx.probe.file_chunk(Path::new(&path), None, 0) {
            Ok(None) => Reading::Gone,
            Ok(Some(file)) => parse(&String::from_utf8_lossy(&file.bytes))
                .map_or(Reading::Unreadable, Reading::There),
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Reading::Gone,
            Err(_) => Reading::Unreadable,
        }
    }

    /// Whether a reading shows that the process that started at `start` has ended.
    fn ended(reading: &Reading, start: u64) -> bool {
        match reading {
            Reading::There(line) => line.start != start || matches!(line.state, 'Z' | 'X'),
            Reading::Gone => true,
            Reading::Unreadable => false,
        }
    }

    /// A member as first read: its line, then its I/O priority.
    struct Member {
        pid: u32,
        line: Line,
        io: Option<c_long>,
    }

    fn member(
        ctx: &Context<'_>,
        pid: u32,
        run: &str,
        unread: &mut BTreeSet<String>,
    ) -> Option<Member> {
        match read(ctx, pid) {
            Reading::There(line) => Some(Member {
                pid,
                line,
                io: ctx.probe.io_priority(pid),
            }),
            Reading::Gone => None,
            Reading::Unreadable => {
                unread.insert(format!("process of run {run} not read"));
                None
            }
        }
    }

    /// The processes under the leader of a record that names no cgroup. `ps` rows only propose
    /// them: a member's own line must name its parent, the leader's its recorded start.
    fn tree(
        ctx: &Context<'_>,
        (root, start): (u32, u64),
        rows: &[(u32, u32)],
        run: &str,
        unread: &mut BTreeSet<String>,
    ) -> Vec<Member> {
        let mut members = Vec::new();
        let mut seen = BTreeSet::new();
        let mut next = vec![(root, None)];
        while let Some((pid, parent)) = next.pop() {
            let Some(found) = member(ctx, pid, run, unread) else {
                continue;
            };
            let belongs = match parent {
                None => found.line.start == start,
                // Limit: a child a subreaper adopted since `ps` listed it is missed this pass.
                Some(parent) => found.line.parent == parent,
            };
            if belongs && seen.insert(pid) {
                let children = rows.iter().filter(|(_, of)| *of == pid);
                next.extend(children.map(|(child, _)| (*child, Some(pid))));
                members.push(found);
            }
        }
        members
    }

    /// The PIDs of a recorded cgroup; `None` when it went with its leader (the run is finished)
    /// or could not be read, which `unread` then names.
    fn listing(
        ctx: &Context<'_>,
        group: &Path,
        (pid, start): (u32, u64),
        run: &str,
        unread: &mut BTreeSet<String>,
    ) -> Option<Vec<u32>> {
        match (
            scope_members(group),
            group.join("cgroup.procs").try_exists(),
        ) {
            (Ok(pids), Ok(true)) => Some(pids),
            (Ok(_), Ok(false)) if ended(&read(ctx, pid), start) => None,
            _ => {
                unread.insert(format!("cgroup of run {run} not read"));
                None
            }
        }
    }

    /// The members of a recorded cgroup, listed again after their first reading: a PID that a
    /// process outside the group took meanwhile is not in that listing.
    fn grouped(
        ctx: &Context<'_>,
        group: &Path,
        leader: (u32, u64),
        run: &str,
        unread: &mut BTreeSet<String>,
    ) -> Option<Vec<Member>> {
        let pids = listing(ctx, group, leader, run, unread)?;
        let mut members: Vec<_> = pids
            .into_iter()
            .filter_map(|pid| member(ctx, pid, run, unread))
            .collect();
        let again = listing(ctx, group, leader, run, unread)?;
        members.retain(|member| again.contains(&member.pid));
        Some(members)
    }

    fn io_name(value: c_long) -> String {
        let class = ["none", "realtime", "best-effort", "idle"]
            .get((value >> 13) as usize)
            .unwrap_or(&"unknown");
        format!("{class} {}", value & 7)
    }

    /// The members above agent priority. Each is read a second time: only one that still lives
    /// with the start time of its first reading is judged by what was read in between.
    fn above(
        ctx: &Context<'_>,
        members: &[Member],
        run: &str,
        unread: &mut BTreeSet<String>,
    ) -> Vec<(String, Value)> {
        let mut found = Vec::new();
        for Member { pid, line, io } in members {
            let now = read(ctx, *pid);
            if ended(&now, line.start) {
                continue;
            }
            if matches!(now, Reading::Unreadable) {
                unread.insert(format!("process of run {run} not read"));
                continue;
            }
            let Some(io) = *io else {
                unread.insert(format!("I/O priority of run {run} not read"));
                continue;
            };
            if line.nice >= Class::AGENT.nice && io_lowered(io) {
                continue;
            }
            let io = io_name(io);
            let text = format!("{} (pid {pid}, nice {}, io {io})", line.command, line.nice);
            let evidence =
                json!({"pid": pid, "command": line.command, "nice": line.nice, "io": io});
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
        let mut rows: Vec<(u32, u32)> = Vec::new();
        ctx.probe.lines("ps", &["-eo", "pid=,ppid="], &mut |line| {
            let mut fields = line.split_whitespace().map(str::parse);
            if let (Some(Ok(pid)), Some(Ok(parent))) = (fields.next(), fields.next()) {
                rows.push((pid, parent));
            }
            Ok(())
        })?;
        let mut signals = Vec::new();
        for record in records
            .iter()
            .filter(|record| record["status"] == "running")
        {
            let (Some(run), Some(leader)) = (record["run_id"].as_str(), identity(record)) else {
                continue;
            };
            match read(ctx, leader.0) {
                Reading::There(line) if line.start == leader.1 => {}
                Reading::Unreadable => {
                    unread.insert(format!("process of run {run} not read"));
                    continue;
                }
                _ => continue,
            }
            let mut members = match record["proc"]["group"].as_str().map(Path::new) {
                None => tree(ctx, leader, &rows, run, &mut unread),
                Some(group) => match grouped(ctx, group, leader, run, &mut unread) {
                    Some(members) => members,
                    None => continue,
                },
            };
            members.sort_by_key(|member| member.pid);
            let found = above(ctx, &members, run, &mut unread);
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
