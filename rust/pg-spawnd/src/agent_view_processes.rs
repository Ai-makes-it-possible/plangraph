//! The agent processes of one computer, read from its process table.
//!
//! A command line is read and dropped: only the fields of `Running` leave this module.
use crate::agent_view_liveness::{Life, Worker};
use crate::agent_view_programs::item_key;
use crate::agent_view_signs::session_sign;
use crate::agent_view_waits::{rank, started_in, Wait};
#[path = "agent_view_process_table.rs"]
mod process_table;
use process_table::{table, text, Process};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::SystemTime,
};

/// One running agent, reduced to what may be published and what joins it to a record.
pub(super) struct Running {
    pub(super) program: &'static str,
    pub(super) name: String,
    pub(super) model: Option<String>,
    pub(super) item: Option<String>,
    /// The last name of its folder; a home folder has none.
    pub(super) folder: Option<String>,
    /// Seconds since the epoch.
    pub(super) started: Option<f64>,
    /// Its own process and those above it up to the next agent, each with its start time.
    pub(super) identities: Vec<(u32, u64)>,
    /// How many identities are the agent and its identified interpreter.
    identified: usize,
    /// The id of its Claude session.
    pub(super) session: Option<String>,
    /// Its last sign of life, in seconds since the epoch.
    pub(super) sign: Option<f64>,
    /// The nearest process above it that is an agent.
    pub(super) above: Option<u32>,
    /// The session in which it was started, as its environment says.
    pub(super) started_in: Option<String>,
    pub(super) wait: Option<Wait>,
}

impl Running {
    pub(super) fn agent_identities(&self) -> &[(u32, u64)] {
        &self.identities[..self.identified]
    }
}

/// The clock of the start times in the process table.
fn ticks() -> f64 {
    #[cfg(unix)]
    // SAFETY: `sysconf` only reads a constant of the system.
    let found = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    #[cfg(not(unix))]
    let found = 100;
    if found > 0 {
        found as f64
    } else {
        100.0
    }
}

/// Seconds since the epoch at which the system started.
fn boot(proc: &Path) -> Option<f64> {
    let stat = text(&proc.join("stat"))?;
    let line = stat.lines().find_map(|line| line.strip_prefix("btime "))?;
    line.trim().parse().ok()
}

/// The key on the standard input, when that is a brief in a file.
fn brief_item(folder: &Path) -> Option<String> {
    let input = folder.join("fd/0");
    fs::metadata(&input).ok().filter(|found| found.is_file())?;
    item_key(&text(&input)?).map(str::to_owned)
}

/// The last part of the branch checked out at `folder`, when it has the shape of an item.
fn branch_item(folder: &Path) -> Option<String> {
    let (at, marker) = folder
        .ancestors()
        .take(32)
        .map(|at| (at, at.join(".git")))
        .find(|(_, marker)| marker.exists())?;
    let git = if marker.is_dir() {
        marker
    } else {
        at.join(text(&marker)?.strip_prefix("gitdir: ")?.trim())
    };
    let head = text(&git.join("HEAD"))?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?;
    let last = branch.rsplit('/').next()?;
    // The shape of an item key, with a project put before it for the one test of that shape.
    let key = format!("any:{last}");
    (item_key(&key) == Some(key.as_str())).then(|| last.to_owned())
}

/// The last name of `folder`, with the account name omitted wherever it occurs.
fn named(folder: &Path, home: &Path) -> Option<String> {
    use super::agent_view_disks::{personal, FolderUse};

    let is_home = personal(folder, home, FolderUse::Process).is_some_and(|(_, own)| own);
    let name = folder.file_name()?.to_str()?;
    (!is_home).then(|| name.to_owned())
}

/// What Claude says of the session that process `pid` runs, if it is still that process.
fn registry(home: &Path, pid: u32, start: u64) -> Value {
    let path = home.join(format!(".claude/sessions/{pid}.json"));
    let found: Value = text(&path)
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if found["procStart"].as_str() == Some(&start.to_string()) {
        found
    } else {
        Value::Null
    }
}

/// The session's own name where a person or a peer gave it, or it comes from a named folder.
fn session_name(session: &Value, folder: Option<&str>) -> Option<String> {
    let name = session["name"].as_str()?;
    let kept = match session["nameSource"].as_str()? {
        "peer" | "user" => true,
        "derived" => folder.is_some_and(|folder| name.starts_with(folder)),
        _ => false,
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || " ._:-".contains(c);
    (kept && !name.is_empty() && name.len() <= 64 && name.chars().all(plain))
        .then(|| name.to_owned())
}

/// The nearest process above `pid` that is an agent, and the processes on the way.
fn above(table: &HashMap<u32, Process>, pid: u32) -> (Option<u32>, Vec<(u32, u64)>) {
    let mut between = Vec::new();
    let mut at = table.get(&pid).map(|process| process.parent);
    while let Some((pid, process)) = at.and_then(|pid| Some((pid, table.get(&pid)?))) {
        if process.agent.is_some() {
            return (Some(pid), between);
        }
        // A made or a torn table could name a process as its own forebear.
        if between.len() > 64 || pid <= 1 {
            break;
        }
        between.push((pid, process.start));
        at = Some(process.parent);
    }
    (None, between)
}

/// What the processes below the agent `top` say that it waits for. What another agent below
/// it runs is that agent's; that there is one is a wait of its own.
fn below(
    table: &HashMap<u32, Process>,
    children: &HashMap<u32, Vec<u32>>,
    top: u32,
) -> Option<Wait> {
    let mut found: Option<Wait> = None;
    let mut seen = HashSet::from([top]);
    let mut open = children.get(&top).cloned().unwrap_or_default();
    while let Some(pid) = open.pop() {
        let Some(process) = table.get(&pid).filter(|_| seen.insert(pid)) else {
            continue;
        };
        let wait = if process.agent.is_some() {
            Some(Wait::Code("agents"))
        } else {
            open.extend(children.get(&pid).into_iter().flatten().copied());
            process.wait.clone()
        };
        let better = |new: &Wait| found.as_ref().is_none_or(|old| rank(new) < rank(old));
        if wait.as_ref().is_some_and(better) {
            found = wait;
        }
    }
    found
}

/// Whether the owner has to answer: Claude says that it waits, or a session that a person
/// attends is idle with nothing running for it.
fn asks(session: &Value, wait: &Option<Wait>) -> bool {
    let attended = session["kind"] == "interactive" && session["entrypoint"] == "cli";
    session["status"] == "waiting" || (session["status"] == "idle" && attended && wait.is_none())
}

/// Observed agents and the reason their scan cannot prove absence, if any.
pub(super) struct Scan {
    pub(super) agents: Vec<Running>,
    pub(super) incomplete: Option<io::Error>,
    pub(super) started: SystemTime,
    starts: HashMap<u32, u64>,
    host_proc: bool,
}

impl Scan {
    pub(super) fn worker_life(&self, worker: Worker) -> Life {
        match self.starts.get(&worker.pid) {
            Some(&start) => worker.compare_start(start),
            None if self.host_proc => worker.life(),
            None => Life::Unknown,
        }
    }
}

#[cfg(test)]
impl Default for Scan {
    fn default() -> Self {
        Self {
            agents: Vec::new(),
            incomplete: None,
            started: SystemTime::now(),
            starts: HashMap::new(),
            host_proc: false,
        }
    }
}

/// The agents in the process table below `proc`, for the user whose home is `home`.
pub(super) fn scan(proc: &Path, home: &Path) -> io::Result<Scan> {
    let started = SystemTime::now();
    let (table, incomplete) = table(proc)?;
    let (boot, ticks) = (boot(proc), ticks());
    // An interpreter and the program that it runs are one agent: the program stands for both.
    let same = |wrapper: u32, pid: u32| {
        let outer = table.get(&wrapper).and_then(|p| p.agent.as_ref());
        let inner = table.get(&pid).and_then(|p| p.agent.as_ref());
        matches!((outer, inner), (Some(o), Some(i)) if o.wrapper && o.program == i.program)
    };
    let wrapped: Vec<u32> = table
        .iter()
        .filter(|(pid, process)| same(process.parent, **pid))
        .map(|(_, process)| process.parent)
        .collect();
    let mut pids: Vec<_> = table.keys().copied().collect();
    pids.sort_unstable();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for &pid in &pids {
        children.entry(table[&pid].parent).or_default().push(pid);
    }
    let mut found = Vec::new();
    for pid in pids {
        let process = &table[&pid];
        let Some(agent) = &process.agent else {
            continue;
        };
        if wrapped.contains(&pid) {
            continue;
        }
        let outer = same(process.parent, pid).then(|| (process.parent, &table[&process.parent]));
        let (top, first) = outer.unwrap_or((pid, process));
        let mut identities = vec![(pid, process.start)];
        if let Some((pid, outer)) = outer {
            identities.push((pid, outer.start));
        }
        let identified = identities.len();
        let (parent, between) = above(&table, top);
        identities.extend(between);
        let folder = proc.join(pid.to_string());
        let cwd = fs::read_link(folder.join("cwd")).ok().map(|cwd| {
            let cwd = cwd.to_string_lossy().into_owned();
            PathBuf::from(cwd.trim_end_matches(" (deleted)"))
        });
        let session = if agent.program == "claude" {
            registry(home, pid, process.start)
        } else {
            Value::Null
        };
        let folder_name = cwd.as_deref().and_then(|cwd| named(cwd, home));
        let item = process
            .item
            .clone()
            .or_else(|| first.item.clone())
            .or_else(|| brief_item(&folder))
            .or_else(|| cwd.as_deref().and_then(branch_item));
        let mut wait = below(&table, &children, pid);
        if asks(&session, &wait) {
            wait = Some(Wait::Code("owner"));
        }
        let own = session["sessionId"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .or(agent.session.as_deref())
            .or_else(|| {
                first
                    .agent
                    .as_ref()
                    .and_then(|first| first.session.as_deref())
            });
        found.push(Running {
            program: agent.program,
            name: session_name(&session, folder_name.as_deref())
                .unwrap_or_else(|| format!("{}-{pid}", agent.program)),
            model: agent
                .model
                .clone()
                .or_else(|| first.agent.as_ref().and_then(|a| a.model.clone())),
            item,
            folder: folder_name,
            started: boot.map(|boot| boot + first.start as f64 / ticks),
            identities,
            identified,
            session: own.map(str::to_owned),
            above: parent,
            started_in: text(&folder.join("environ"))
                .and_then(|environ| started_in(&environ))
                .filter(|started| Some(started.as_str()) != own),
            wait,
            sign: session_sign(home, &session),
        });
    }
    Ok(Scan {
        agents: found,
        incomplete,
        started,
        starts: table
            .into_iter()
            .map(|(pid, process)| (pid, process.start))
            .collect(),
        host_proc: proc == Path::new("/proc"),
    })
}

/// The agents that run now, or why the process table was not read in time.
pub(super) fn running(home: &Path) -> io::Result<Scan> {
    let (sent, scanned) = mpsc::channel();
    let home = home.to_owned();
    let proc = std::env::var_os("PLANGRAPH_AGENTS_PROC")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/proc".into());
    thread::spawn(move || {
        let _ = sent.send(scan(&proc, &home));
    });
    scanned
        .recv_timeout(crate::agent_view_measure::budget())
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

#[cfg(all(test, target_os = "linux"))]
#[path = "agent_view_signs_tests.rs"]
mod signs_tests;
#[cfg(all(test, target_os = "linux"))]
#[path = "agent_view_processes_tests.rs"]
mod tests;
#[cfg(all(test, target_os = "linux"))]
#[path = "agent_view_waits_tests.rs"]
mod waits_tests;
