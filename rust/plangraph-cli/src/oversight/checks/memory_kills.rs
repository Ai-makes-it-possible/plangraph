//! Name the processes that the kernel or earlyoom killed on each host, by class, for the
//! host memory row. A journal that cannot be read is unknown, never a journal without kills.

use crate::oversight::{
    finding::{Severity, Signal},
    probe::Probe,
};
use pg_worker_core::priority::WORK_OOM_SCORE;
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;

/// How far back a row names kills.
const SINCE: &str = "--since=-1h";
/// How many kills one summary names; the evidence holds all of them.
const LISTED: usize = 8;
/// Process names of compilers, linkers and the compile cache.
const BUILD: [&str; 10] = [
    "cargo",
    "rustc",
    "sccache",
    "clippy-driver",
    "cc",
    "cc1",
    "cc1plus",
    "ld",
    "rust-lld",
    "mold",
];

/// A host and the command prefix that reaches it, empty for this computer.
pub(super) struct Host {
    pub host: String,
    pub route: Result<Vec<String>, String>,
}

/// One process that was ended for lack of memory.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Kill {
    pid: u32,
    process: String,
    /// `keeper`, `orchestration`, `writer-or-review`, `build`, `session` or `other`.
    class: &'static str,
    by: &'static str,
    at: u64,
}

/// What one pass found on all hosts.
#[derive(Default)]
pub(super) struct Found {
    /// The kills of each host; `None` where the journal cannot be read.
    pub kills: BTreeMap<String, Option<Vec<Kill>>>,
    pub unknown: Vec<String>,
    pub signals: Vec<Signal>,
}

/// Read every host's journal and raise one warning for each host with kills.
pub(super) fn collect(probe: &dyn Probe, hosts: &[Host]) -> Found {
    let mut found = Found::default();
    for Host { host, route } in hosts {
        let read = route.as_ref().ok().map(|route| read(probe, route));
        let Some(Ok(kills)) = read else {
            found.unknown.push(host.clone());
            found.kills.insert(host.clone(), None);
            continue;
        };
        if !kills.is_empty() {
            found.signals.push(signal(host, &kills));
        }
        found.kills.insert(host.clone(), Some(kills));
    }
    found
}

/// Name each kill with its class.
fn signal(host: &str, kills: &[Kill]) -> Signal {
    let mut names: Vec<String> = kills
        .iter()
        .take(LISTED)
        .map(|kill| format!("{} {} ({})", kill.class, kill.process, kill.pid))
        .collect();
    if kills.len() > LISTED {
        names.push(format!("and {} more", kills.len() - LISTED));
    }
    let mut signal = Signal::new(
        host,
        Severity::Warn,
        &format!(
            "{host} killed for lack of memory in the last hour: {}",
            names.join(", ")
        ),
    );
    signal.key = Some("killed".into());
    signal.evidence = json!({"host": host, "killed": kills});
    signal
}

/// Run `journalctl` on the host behind `route`.
fn journal(probe: &dyn Probe, route: &[String], args: &[&str]) -> Result<String, String> {
    let mut command: Vec<&str> = route.iter().map(String::as_str).collect();
    command.push("journalctl");
    command.extend(args);
    let output = probe.run(command[0], &command[1..])?;
    if output.code != Some(0) {
        return Err("journalctl failed".into());
    }
    Ok(output.stdout)
}

/// The kills of one host. Without access to the system journal `journalctl` answers with
/// nothing, so the entry of the first process is asked for before an empty answer counts.
pub(super) fn read(probe: &dyn Probe, route: &[String]) -> Result<Vec<Kill>, String> {
    if journal(probe, route, &["--system", "-q", "-n", "1", "_PID=1"])?
        .trim()
        .is_empty()
    {
        return Err("the system journal is not readable".into());
    }
    let lines = journal(
        probe,
        route,
        &[
            "-q",
            "--no-pager",
            "-o",
            "short-unix",
            SINCE,
            "_TRANSPORT=kernel",
            "+",
            "_SYSTEMD_UNIT=earlyoom.service",
        ],
    )?;
    Ok(parse(&lines))
}

/// Kills in the order of the journal, each process once.
fn parse(journal: &str) -> Vec<Kill> {
    let mut cgroups = BTreeMap::new();
    let mut kills: Vec<Kill> = Vec::new();
    for line in journal.lines() {
        let Some((at, source, message)) = entry(line) else {
            continue;
        };
        let victim = if source == "kernel" {
            if let Some((pid, cgroup)) = constraint(message) {
                cgroups.insert(pid, cgroup);
            }
            kernel_victim(message).map(|(pid, name, score)| (pid, name, score, "kernel"))
        } else if source.starts_with("earlyoom") {
            earlyoom_victim(message).map(|(pid, name)| (pid, name, None, "earlyoom"))
        } else {
            None
        };
        let Some((pid, name, score, by)) = victim else {
            continue;
        };
        if kills.iter().any(|kill| kill.pid == pid) {
            continue;
        }
        let cgroup = cgroups.get(&pid).copied().unwrap_or_default();
        kills.push(Kill {
            pid,
            process: name.to_owned(),
            class: class(name, cgroup, score),
            by,
            at,
        });
    }
    kills
}

/// Time, source and message of one `short-unix` line.
fn entry(line: &str) -> Option<(u64, &str, &str)> {
    let (at, rest) = line.split_once(' ')?;
    let (at, _) = at.split_once('.')?;
    let (_host, rest) = rest.split_once(' ')?;
    let (source, message) = rest.split_once(": ")?;
    Some((at.parse().ok()?, source, message))
}

/// The process and cgroup of the kernel's `oom-kill:` line.
fn constraint(message: &str) -> Option<(u32, &str)> {
    let fields = message.strip_prefix("oom-kill:")?;
    let field = |name: &str| fields.split(',').find_map(|field| field.strip_prefix(name));
    Some((field("pid=")?.parse().ok()?, field("task_memcg=")?))
}

/// The process, its name and its score from the kernel's kill line.
fn kernel_victim(message: &str) -> Option<(u32, &str, Option<i32>)> {
    let (_, victim) = message.split_once("Killed process ")?;
    let (pid, rest) = victim.split_once(" (")?;
    let (name, rest) = rest.split_once(") total-vm:")?;
    let score = rest
        .split_once("oom_score_adj:")
        .and_then(|(_, score)| score.trim().parse().ok());
    Some((pid.parse().ok()?, name, score))
}

/// The process and its name from earlyoom's signal line. It names no score adjustment.
fn earlyoom_victim(message: &str) -> Option<(u32, &str)> {
    let (_, victim) = message
        .strip_prefix("sending SIG")?
        .split_once(" to process ")?;
    let (pid, rest) = victim.split_once(' ')?;
    let (_, rest) = rest.split_once('"')?;
    let (name, _) = rest.split_once("\":")?;
    Some((pid.parse().ok()?, name))
}

/// The class of a killed process. A compiler is a build wherever it ran; otherwise the
/// score decides, since a writer or review may carry the same name as a session.
fn class(name: &str, cgroup: &str, score: Option<i32>) -> &'static str {
    let version = name.starts_with(|c: char| c.is_ascii_digit())
        && name.contains('.')
        && name.chars().all(|c| c.is_ascii_digit() || c == '.');
    if name.starts_with("plangraph-keepe") {
        "keeper"
    } else if BUILD.contains(&name)
        || name.starts_with("build-script")
        || cgroup.contains("sccache")
    {
        "build"
    } else if score.is_some_and(|score| score >= WORK_OOM_SCORE)
        || cgroup.contains("opencode")
        || name.starts_with("opencode")
    {
        "writer-or-review"
    } else if name.starts_with("claude") || name.starts_with("herdr") || version {
        match score {
            Some(_) => "orchestration",
            None => "session",
        }
    } else {
        "other"
    }
}

#[cfg(test)]
#[path = "memory_kills_tests.rs"]
mod tests;
