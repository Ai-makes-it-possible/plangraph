//! The agent processes of one computer, read from its process table.
//!
//! A command line is read and dropped: only the fields of `Running` leave this module.
use crate::agent_view_programs::{classify, fleet_role, item_key, Agent};
use crate::agent_view_signs::session_sign;
use crate::agent_view_waits::{rank, started_in, wait_of, Wait};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

/// The measurement beside the scan has the same limit.
/// Of a command line, a brief or a registry file, as much as is read.
const BYTES: u64 = 262_144;

/// One running agent, reduced to what may be published and what joins it to a record.
pub(super) struct Running {
    pub(super) program: &'static str,
    pub(super) name: String,
    pub(super) model: Option<String>,
    pub(super) item: Option<String>,
    pub(super) role: Option<&'static str>,
    /// The last name of its folder; a home folder has none.
    pub(super) folder: Option<String>,
    /// Seconds since the epoch.
    pub(super) started: Option<f64>,
    /// Its own process and those above it up to the next agent, each with its start time.
    pub(super) identities: Vec<(u32, u64)>,
    worker_identity_count: usize,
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
    /// The agent process and its wrapper, with any other ancestors excluded.
    pub(super) fn worker_identities(&self) -> &[(u32, u64)] {
        &self.identities[..self.worker_identity_count]
    }
}

struct Process {
    parent: u32,
    start: u64,
    agent: Option<Agent>,
    item: Option<String>,
    /// What its command line says that an agent above it waits for.
    wait: Option<Wait>,
}

/// The first bytes of a regular file or of a process table entry, as text.
fn text(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Parent and start time of one process; a process that has exited is none.
fn stat(line: &str) -> Option<(u32, u64)> {
    let fields: Vec<_> = line.rsplit_once(')')?.1.split_ascii_whitespace().collect();
    (!matches!(*fields.first()?, "Z" | "X"))
        .then_some((fields.get(1)?.parse().ok()?, fields.get(19)?.parse().ok()?))
}

/// The process identity and command line read from one process directory.
fn command(
    folder: &Path,
    mut read: impl FnMut(&Path) -> Option<String>,
) -> Option<(u32, u64, String)> {
    let path = folder.join("stat");
    let (parent, start) = stat(&read(&path)?)?;
    let line = read(&folder.join("cmdline")).unwrap_or_default();
    let (_, after) = stat(&read(&path)?)?;
    (start == after).then_some((parent, start, line))
}

/// The processes of the table. One that ends or hides while it is read is left out.
fn table(proc: &Path) -> io::Result<HashMap<u32, Process>> {
    let mut found = HashMap::new();
    for entry in fs::read_dir(proc)? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        let folder = entry.path();
        let Some((parent, start, line)) = command(&folder, text) else {
            continue;
        };
        let argv: Vec<_> = line.split_terminator('\0').map(str::to_owned).collect();
        let Some(agent) = current_evidence(&folder, start, || classify(&argv, &folder)) else {
            continue;
        };
        let item = agent
            .is_some()
            .then(|| {
                argv.iter()
                    .find_map(|word| item_key(word))
                    .map(str::to_owned)
            })
            .flatten();
        let process = Process {
            parent,
            start,
            wait: agent.is_none().then(|| wait_of(&argv)).flatten(),
            agent,
            item,
        };
        found.insert(pid, process);
    }
    Ok(found)
}

/// Discard evidence if the process was replaced while it was collected.
fn current_evidence<T>(folder: &Path, start: u64, collect: impl FnOnce() -> T) -> Option<T> {
    let evidence = collect();
    let (_, after) = stat(&text(&folder.join("stat"))?)?;
    (start == after).then_some(evidence)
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

/// The agents in the process table below `proc`, for the user whose home is `home`.
pub(super) fn scan(proc: &Path, home: &Path) -> io::Result<Vec<Running>> {
    let table = table(proc)?;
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
        let worker_identity_count = identities.len();
        let (parent, between) = above(&table, top);
        identities.extend(between);
        let folder = proc.join(pid.to_string());
        let cwd = fs::read_link(folder.join("cwd")).ok().map(|cwd| {
            let cwd = cwd.to_string_lossy().into_owned();
            PathBuf::from(cwd.trim_end_matches(" (deleted)"))
        });
        let session = registry(home, pid, process.start);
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
        let own = session["sessionId"].as_str();
        let name = session_name(&session, folder_name.as_deref());
        let first_agent = first.agent.as_ref();
        let role = first_agent
            .and_then(|agent| agent.order_role)
            .or(agent.order_role)
            .or(agent.mode_role)
            .or_else(|| first_agent.and_then(|agent| agent.mode_role))
            .or_else(|| {
                if agent.program == "claude"
                    && matches!(session["nameSource"].as_str(), Some("user" | "peer"))
                {
                    name.as_deref().and_then(fleet_role)
                } else {
                    None
                }
            })
            .or(agent.fleet_role)
            .or_else(|| first_agent.and_then(|agent| agent.fleet_role));
        found.push(Running {
            program: agent.program,
            name: name.unwrap_or_else(|| format!("{}-{pid}", agent.program)),
            role,
            model: agent
                .model
                .clone()
                .or_else(|| first.agent.as_ref().and_then(|a| a.model.clone())),
            item,
            folder: folder_name,
            started: boot.map(|boot| boot + first.start as f64 / ticks),
            identities,
            worker_identity_count,
            session: own.map(str::to_owned),
            above: parent,
            started_in: text(&folder.join("environ"))
                .and_then(|environ| started_in(&environ))
                .filter(|started| Some(started.as_str()) != own),
            wait,
            sign: session_sign(home, &session),
        });
    }
    Ok(found)
}

/// The agents that run now, or why the process table was not read in time.
pub(super) fn running(home: &Path) -> io::Result<Vec<Running>> {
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
#[path = "agent_view_roles_tests.rs"]
mod role_tests;
#[cfg(all(test, target_os = "linux"))]
#[path = "agent_view_signs_tests.rs"]
mod signs_tests;
#[cfg(all(test, target_os = "linux"))]
#[path = "agent_view_processes_tests.rs"]
mod tests;
#[cfg(all(test, target_os = "linux"))]
#[path = "agent_view_waits_tests.rs"]
mod waits_tests;
