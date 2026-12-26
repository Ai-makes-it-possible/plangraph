//! Derive privileges from a live process and the program's launch register.
use super::{home, read_json, Config};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Actor {
    Orchestrator(String),
    Agent,
    Terminal,
    Unknown,
}

/// Identify the nearest agent. A subagent or unverified session has writer privileges.
pub fn actor(config: &Config, event: Option<&Value>) -> Actor {
    #[cfg(target_os = "linux")]
    {
        let Some(lineage) = lineage(Path::new("/proc")) else {
            return Actor::Unknown;
        };
        if let Some(agent) = lineage.iter().find(|process| agent_binary(&process.exe)) {
            if event
                .is_some_and(|event| event["agent_id"].as_str().is_some_and(|id| !id.is_empty()))
            {
                return Actor::Agent;
            }
            return orchestrator(config, agent, event).unwrap_or(Actor::Agent);
        }
        if lineage.iter().any(|process| process.terminal) {
            return Actor::Terminal;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (config, event);
    Actor::Unknown
}

/// A configured role is privileged only with a matching, live session registration.
#[cfg(target_os = "linux")]
fn orchestrator(config: &Config, agent: &Process, event: Option<&Value>) -> Option<Actor> {
    if agent.exe.file_name()?.to_str()? != "claude" {
        return None;
    }
    let root = config.launch_state.as_ref()?;
    let path = home()
        .ok()?
        .join(".claude/sessions")
        .join(format!("{}.json", agent.pid));
    let session: Value = read_json(&path).ok()?;
    if session["pid"].as_u64()? != u64::from(agent.pid) {
        return None;
    }
    let start = &session["procStart"];
    if start.as_u64().or_else(|| start.as_str()?.parse().ok())? != agent.start {
        return None;
    }
    let id = session["sessionId"].as_str()?.to_owned();
    if event.is_some_and(|event| event["session_id"].as_str() != Some(id.as_str())) {
        return None;
    }
    for role in ["router", "routing", "orchestrator"] {
        let record: Value = match read_json(&root.join("launch").join(format!("{role}.json"))) {
            Ok(record) => record,
            Err(_) => continue,
        };
        if record["name"] == role && record["session_id"] == id && record["parent"].is_null() {
            return Some(Actor::Orchestrator(id));
        }
    }
    None
}

/// Agent applications are a boundary even if a program launched them.
pub fn agent_binary(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(name, "claude" | "codex" | "opencode" | "gemini")
                || name.starts_with("claude-")
                || name.starts_with("codex-")
        })
}

#[cfg(target_os = "linux")]
pub struct Process {
    pub pid: u32,
    pub start: u64,
    pub exe: PathBuf,
    parent: u32,
    terminal: bool,
}

/// Decode one process from procfs and bind it to its executable and start tick.
#[cfg(target_os = "linux")]
fn process(proc_root: &Path, pid: u32) -> Option<Process> {
    let dir = proc_root.join(pid.to_string());
    let stat = fs::read_to_string(dir.join("stat")).ok()?;
    let (_, _, start) = pg_worker_core::run::group_unix::parse_stat(&stat)?;
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_ascii_whitespace();
    let parent = fields.nth(1)?.parse().ok()?;
    let terminal = fields.nth(2)?.parse::<i64>().ok()? != 0;
    let exe = fs::read_link(dir.join("exe")).ok()?;
    Some(Process {
        pid,
        start,
        exe,
        parent,
        terminal,
    })
}

/// Read the process ancestry and abandon privilege on an unresolvable parent.
#[cfg(target_os = "linux")]
pub fn lineage(proc_root: &Path) -> Option<Vec<Process>> {
    let mut pid = std::process::id();
    let mut lineage = Vec::new();
    while pid > 1 && lineage.len() < 100 {
        let record = process(proc_root, pid)?;
        pid = record.parent;
        lineage.push(record);
    }
    (pid <= 1).then_some(lineage)
}
