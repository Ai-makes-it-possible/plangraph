//! The agent processes of one computer, read from its process table.
//!
//! A command line is read and dropped: only the fields of `Running` leave this module.
use crate::agent_view_harness::checkout;
use crate::agent_view_programs::{classify, item_key, Agent};
use crate::agent_view_signs::session_sign;
use crate::agent_view_waits::{rank, started_in, wait_of, Wait};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

/// The measurement beside the scan has the same limit.
/// Of a command line, a brief or a registry file, as much as is read.
const BYTES: u64 = 262_144;

/// Readable agents and the reasons any required process entries could not be read.
pub(crate) struct Scan {
    pub(super) agents: Vec<Running>,
    pub(super) failures: BTreeSet<&'static str>,
}

/// One running agent, reduced to what may be published and what joins it to a record.
pub(super) struct Running {
    pub(super) writer: bool,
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

struct Process {
    parent: u32,
    start: u64,
    agent: Option<Agent>,
    item: Option<String>,
    /// What its command line says that an agent above it waits for.
    wait: Option<Wait>,
}

/// Read at most the requested bytes, without waiting for a pipe to open.
fn read_text(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    read_bytes(options.open(path).ok()?, limit).ok()
}

/// Read a bounded prefix from an opened regular file.
fn read_bytes(file: fs::File, limit: u64) -> io::Result<Vec<u8>> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The first bytes of a process table entry, as text.
fn text(path: &Path) -> Option<String> {
    Some(String::from_utf8_lossy(&read_text(path, BYTES)?).into_owned())
}

/// Read bounded checkout metadata only when the entire file fits.
pub(super) fn metadata_text(path: &Path, limit: u64) -> Option<String> {
    let bytes = read_text(path, limit + 1)?;
    (bytes.len() as u64 <= limit)
        .then(|| String::from_utf8(bytes).ok())
        .flatten()
}

/// Resolve one structured brief assignment. Stdin may also name an item in plain prose.
pub(super) fn brief_key(brief: &str, stdin: bool) -> Option<String> {
    let keys = pg_worker_core::test_postgres::brief_keys(brief);
    match keys.as_slice() {
        [key] => Some(key.clone()),
        [] if stdin => item_key(brief).map(str::to_owned),
        _ => None,
    }
}

/// Parent and start time of one process; a process that has exited is none.
fn stat(line: &str) -> Option<(u32, u64)> {
    let fields: Vec<_> = line.rsplit_once(')')?.1.split_ascii_whitespace().collect();
    (!matches!(*fields.first()?, "Z" | "X"))
        .then_some((fields.get(1)?.parse().ok()?, fields.get(19)?.parse().ok()?))
}

/// Read the table within the caller's deadline and report entries that fail while it is live.
fn table(proc: &Path, failures: &mut BTreeSet<&'static str>) -> io::Result<HashMap<u32, Process>> {
    let mut found = HashMap::new();
    for entry in fs::read_dir(proc)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|name| name.parse().ok()) else {
            continue;
        };
        let folder = entry.path();
        // The collector applies its deadline to required reads.
        let mut read =
            |name| match fs::File::open(folder.join(name)).and_then(|f| read_bytes(f, BYTES)) {
                Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
                Err(error)
                    if error.raw_os_error() == Some(libc::ESRCH)
                        || (error.kind() == io::ErrorKind::NotFound
                            && matches!(folder.try_exists(), Ok(false))) =>
                {
                    None
                }
                Err(error) => {
                    failures.insert(crate::agent_view::why(&error));
                    None
                }
            };
        let Some((parent, start)) = read("stat").and_then(|line| stat(&line)) else {
            continue;
        };
        let line = read("cmdline").unwrap_or_default();
        let argv: Vec<_> = line.split_terminator('\0').map(str::to_owned).collect();
        let agent = classify(&argv);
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
    brief_key(&text(&input)?, true)
}

/// The last part of the checked-out branch, when it has the shape of an item.
fn branch_item(branch: &str) -> Option<String> {
    let last = branch.rsplit('/').next()?;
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
pub(super) fn scan(proc: &Path, home: &Path) -> io::Result<Scan> {
    let mut failures = BTreeSet::new();
    let table = table(proc, &mut failures)?;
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
        let (parent, between) = above(&table, top);
        identities.extend(between);
        let folder = proc.join(pid.to_string());
        let cwd = fs::read_link(folder.join("cwd")).ok().map(|cwd| {
            let cwd = cwd.to_string_lossy().into_owned();
            PathBuf::from(cwd.trim_end_matches(" (deleted)"))
        });
        let session = registry(home, pid, process.start);
        let folder_name = cwd.as_deref().and_then(|cwd| named(cwd, home));
        let branch = cwd
            .as_deref()
            .and_then(checkout::branch)
            .map(|(_, branch)| branch);
        let item = process
            .item
            .clone()
            .or_else(|| first.item.clone())
            .or_else(|| brief_item(&folder))
            .or_else(|| branch.as_deref().and_then(branch_item));
        let mut wait = below(&table, &children, pid);
        if asks(&session, &wait) {
            wait = Some(Wait::Code("owner"));
        }
        let own = session["sessionId"].as_str();
        found.push(Running {
            writer: branch.as_deref().is_some_and(checkout::writer_branch),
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
        failures,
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
