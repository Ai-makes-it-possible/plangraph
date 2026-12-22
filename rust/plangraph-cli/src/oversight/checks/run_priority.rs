//! Report fleet run and build processes that still stand at nice 0 (D-7489). A process is the
//! fleet's by the run or build marker it inherited, so the keeper, pg-spawnd and interactive
//! sessions, which carry none, are never listed.

use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use pg_worker_core::{
    cargo_build_target::PIN_ENV,
    run::{group::RUNS_SLICE, record::HELPER_OWNER_ENV},
    writer_publish::WRITER_RUN_ID,
};
use serde_json::json;
use std::{collections::BTreeMap, path::Path};

pub(super) const ID: &str = "run.priority";
const BUILD_TOOLS: [&str; 7] = [
    "cargo",
    "cargo-nextest",
    "clippy-driver",
    "rustc",
    "rustdoc",
    "rustfmt",
    "pytest",
];

/// One `ps` row at nice 0.
struct Process {
    pid: u32,
    parent: u32,
    tty: bool,
    command: String,
}

/// Parse `pid ppid ni tty comm`; only rows at nice 0 matter. The command may hold spaces.
fn parse(line: &str) -> Option<Process> {
    let mut fields = line.split_whitespace();
    let pid = fields.next()?.parse().ok()?;
    let parent = fields.next()?.parse().ok()?;
    if fields.next()? != "0" {
        return None;
    }
    let tty = fields.next()? != "?";
    let command = fields.collect::<Vec<_>>().join(" ");
    Some(Process {
        pid,
        parent,
        tty,
        command,
    })
}

/// Read one process file; a process that ended or belongs to another user reads as empty.
fn read(ctx: &Context<'_>, pid: u32, name: &str) -> Vec<u8> {
    let path = format!("/proc/{pid}/{name}");
    ctx.probe
        .file_chunk(Path::new(&path), None, 0)
        .ok()
        .flatten()
        .map_or_else(Vec::new, |file| file.bytes)
}

fn variable<'a>(environ: &'a [u8], name: &str) -> Option<&'a str> {
    environ.split(|byte| *byte == 0).find_map(|entry| {
        let value = entry.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
        std::str::from_utf8(value)
            .ok()
            .filter(|value| !value.is_empty())
    })
}

/// The detached supervisor of a seat: `-c <bootstrap> .../supervisor-<id>.stderr.log`.
fn supervisor(cmdline: &[u8]) -> Option<&str> {
    let mut args = cmdline
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty());
    args.nth(1).filter(|flag| *flag == b"-c")?;
    let log = std::str::from_utf8(args.next_back()?).ok()?;
    let name = log.rsplit('/').next()?.strip_suffix(".stderr.log")?;
    name.starts_with("supervisor-").then_some(name)
}

/// The run a process belongs to, from what it inherited, its run scope or its supervisor.
fn run_of(ctx: &Context<'_>, process: &Process, environ: &[u8], cgroup: &str) -> Option<String> {
    let owner = variable(environ, HELPER_OWNER_ENV)
        .and_then(|record| Path::new(record).parent()?.file_name()?.to_str());
    let scope = || {
        let unit = cgroup.split(&format!("/{RUNS_SLICE}/")).nth(1)?;
        unit.lines()
            .next()?
            .split_once(".scope")?
            .0
            .strip_prefix("pg-")
    };
    if let Some(run) = owner
        .or_else(|| variable(environ, WRITER_RUN_ID))
        .or_else(scope)
    {
        return Some(run.to_owned());
    }
    [process.pid, process.parent]
        .into_iter()
        .find_map(|pid| supervisor(&read(ctx, pid, "cmdline")).map(str::to_owned))
}

/// A build tool with a fleet Cargo target, outside a terminal or login session.
fn is_fleet_build(process: &Process, environ: &[u8], cgroup: &str) -> bool {
    BUILD_TOOLS.contains(&process.command.as_str())
        && !process.tty
        && variable(environ, "SSH_TTY").is_none()
        && !cgroup.contains("/session-")
        && [PIN_ENV, "PLANGRAPH_CARGO_TARGET_DIR"]
            .iter()
            .any(|name| variable(environ, name).is_some())
}

/// Report each run, and each build outside a run, that has a process at nice 0.
#[cfg(target_os = "linux")]
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    observe(ctx)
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

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn observe(ctx: &Context<'_>) -> Result<Observation, String> {
    let mut rows = Vec::new();
    ctx.probe
        .lines("ps", &["-eo", "pid=,ppid=,ni=,tty=,comm="], &mut |line| {
            rows.extend(parse(line));
            Ok(())
        })?;
    let mut found: BTreeMap<Option<String>, Vec<Process>> = BTreeMap::new();
    for process in rows {
        let environ = read(ctx, process.pid, "environ");
        let cgroup = String::from_utf8_lossy(&read(ctx, process.pid, "cgroup")).into_owned();
        let run = run_of(ctx, &process, &environ, &cgroup);
        if run.is_some() || is_fleet_build(&process, &environ, &cgroup) {
            found.entry(run).or_default().push(process);
        }
    }
    let signals = found
        .into_iter()
        .map(|(run, processes)| {
            let listed: Vec<_> = processes
                .iter()
                .map(|process| format!("{} (pid {})", process.command, process.pid))
                .collect();
            let subject = run
                .as_deref()
                .map_or_else(|| "build".into(), |run| format!("run {run}"));
            let mut signal = Signal::new(
                run.as_deref().unwrap_or("build"),
                Severity::Warn,
                &format!("{subject} stands at nice 0: {}", listed.join(", ")),
            );
            signal.evidence = json!({
                "run": run,
                "processes": processes
                    .iter()
                    .map(|process| json!({"pid": process.pid, "command": process.command}))
                    .collect::<Vec<_>>(),
            });
            signal
        })
        .collect();
    Ok(Observation {
        signals,
        data: serde_json::Value::Null,
        complete: true,
        blind: None,
    })
}

#[cfg(all(test, target_os = "linux"))]
#[path = "run_priority_tests.rs"]
mod tests;
