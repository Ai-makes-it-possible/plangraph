//! Process-specific Linux inventory and exact identity evidence for signalling.
use super::{arguments, Policy, ProcDir};
use crate::run::{
    group_member::Member,
    group_unix::{parse_process_stat, ProcStat, CGROUP_V2_PREFIX},
    record::HELPER_OWNER_ENV,
};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    time::Instant,
};

pub(super) struct Process {
    pub stat: ProcStat,
    pub cwd: Option<PathBuf>,
    pub argv: Vec<OsString>,
    pub owner: Option<PathBuf>,
    pub cgroup: Option<PathBuf>,
    pub eligible_uid_namespace: bool,
    pub interactive: bool,
    pub input_pipe: Option<PathBuf>,
    pub output_pipe: Option<PathBuf>,
}

impl Process {
    /// Return the pinned-signal identity for this snapshot row.
    pub(super) fn member(&self) -> Member {
        Member {
            pid: self.stat.pid,
            start_time: self.stat.start,
            group: self.stat.group,
        }
    }

    /// Resolve an executable name without emitting the rest of the argument vector.
    pub(super) fn program(&self) -> &str {
        self.argv
            .first()
            .and_then(|arg| Path::new(arg).file_name())
            .and_then(OsStr::to_str)
            .unwrap_or("")
    }

    /// Match cwd or a supported argument position to a configured root.
    pub(super) fn path(&self, policy: &Policy) -> Option<&Path> {
        let cwd = self.cwd.as_deref();
        let enrolled_cwd = cwd.filter(|path| policy.enrolled(path));
        let program = self.program();
        let wrapper_cwd = arguments::cwd(program, &self.argv).ok()?;
        let argument = match program {
            "tail" => self.follow_path(),
            "plangraph" if self.argv.get(1).is_some_and(|arg| arg == "watcher-run") => {
                match self.argv.as_slice() {
                    [_, _, path] => Some(Path::new(path)),
                    _ => return None,
                }
            }
            _ => wrapper_cwd,
        };
        if let Some(argument) = argument {
            if !policy.enrolled(argument) || cwd.is_some_and(|path| policy.protected(path)) {
                return None;
            }
            if wrapper_cwd.is_some()
                && enrolled_cwd
                    .is_some_and(|path| !path.starts_with(argument) && !argument.starts_with(path))
            {
                return None;
            }
        }
        enrolled_cwd.or(argument)
    }

    /// Accept an explicit follow option and one unambiguous absolute operand.
    pub(super) fn follow_path(&self) -> Option<&Path> {
        (self.program() == "tail")
            .then(|| arguments::followed_file(&self.argv))
            .flatten()
    }

    #[cfg(test)]
    /// Populate uniform kernel evidence for an unattended fixture.
    pub(super) fn fixture(pid: u32, parent: u32, cwd: PathBuf, owner: PathBuf) -> Self {
        Self {
            stat: ProcStat {
                pid,
                parent,
                group: 30,
                session: 29,
                tty: 0,
                state: 'S',
                start: 200,
            },
            cwd: Some(cwd),
            argv: vec![if pid == 30 { "bwrap" } else { "rg" }.into()],
            owner: Some(owner),
            cgroup: Some("/user.slice/test.scope".into()),
            eligible_uid_namespace: true,
            interactive: false,
            input_pipe: None,
            output_pipe: None,
        }
    }
}

pub(super) struct Snapshot {
    pub processes: BTreeMap<u32, Process>,
    pub boot: String,
    pub boot_time: f64,
    pub uptime_ticks: u64,
    pub ticks_per_second: u64,
}

impl Snapshot {
    /// Compute a duration against the same monotonic kernel timescale as /proc stat. The uptime is
    /// rounded down, so a process that has just started can lie one tick after it: its age is 0.
    pub(super) fn age(&self, process: &Process) -> u64 {
        self.uptime_ticks.saturating_sub(process.stat.start) / self.ticks_per_second
    }

    /// Resolve a process start on the current boot to compare with recorded activation.
    pub(super) fn started(&self, process: &Process) -> f64 {
        self.boot_time + process.stat.start as f64 / self.ticks_per_second as f64
    }

    /// Test strictly older than the configured threshold, including subsecond ticks.
    pub(super) fn older_than(&self, process: &Process, seconds: u64) -> bool {
        self.uptime_ticks
            .checked_sub(process.stat.start)
            .is_some_and(|ticks| ticks > seconds.saturating_mul(self.ticks_per_second))
    }
}

/// Read live PIDs and preserve unusable rows as vetoes within their groups.
pub(super) fn inventory(end: Instant) -> io::Result<Snapshot> {
    let proc = Path::new("/proc");
    let this = proc.join("self");
    let namespace = fs::metadata(this.join("ns/pid"))?;
    // SAFETY: geteuid and sysconf do not dereference pointers.
    let (uid, hz) = unsafe { (libc::geteuid(), libc::sysconf(libc::_SC_CLK_TCK)) };
    let hz = u64::try_from(hz)
        .ok()
        .filter(|ticks| *ticks > 0)
        .ok_or_else(|| io::Error::other("kernel clock ticks unavailable"))?;
    let boot = fs::read_to_string(proc.join("sys/kernel/random/boot_id"))?
        .trim()
        .to_owned();
    let boot_time = fs::read_to_string(proc.join("stat"))?
        .lines()
        .find_map(|line| {
            line.strip_prefix("btime ")
                .and_then(|value| value.parse::<u64>().ok())
        })
        .ok_or_else(|| io::Error::other("kernel boot time unavailable"))?
        as f64;
    let uptime: f64 = fs::read_to_string(proc.join("uptime"))?
        .split_whitespace()
        .next()
        .and_then(|value| value.parse().ok())
        .filter(|value: &f64| value.is_finite() && *value > 0.0)
        .ok_or_else(|| io::Error::other("kernel uptime unavailable"))?;
    if boot.is_empty() {
        return Err(io::Error::other("kernel boot identity unavailable"));
    }
    let mut processes = BTreeMap::new();
    for entry in fs::read_dir(proc)? {
        super::check_time(end)?;
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if let Some(row) = read_process(&ProcDir::new(&entry.path()), pid, &namespace, uid)? {
            processes.insert(pid, row);
        }
    }
    if !processes.contains_key(&std::process::id()) || !processes.contains_key(&1) {
        return Err(io::Error::other("incomplete process table"));
    }
    Ok(Snapshot {
        processes,
        boot,
        boot_time,
        uptime_ticks: (uptime * hz as f64) as u64,
        ticks_per_second: hz,
    })
}

/// Skip disappeared processes and keep incomplete inspections as group vetoes.
pub(super) fn read_process(
    dir: &ProcDir<'_>,
    pid: u32,
    namespace: &fs::Metadata,
    uid: u32,
) -> io::Result<Option<Process>> {
    let stat = match read_stat(dir, pid) {
        Ok(stat) => stat,
        Err(error) if process_gone(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut row = Process {
        stat,
        cwd: None,
        argv: Vec::new(),
        owner: None,
        cgroup: None,
        eligible_uid_namespace: false,
        interactive: true,
        input_pipe: None,
        output_pipe: None,
    };
    if stat.exited() || pid <= 1 {
        return Ok(Some(row));
    }
    match dir.read("", |path| fs::metadata(path)) {
        Ok(meta) if meta.uid() == uid => (),
        Err(error) if process_gone(&error) => return Ok(None),
        _ => return Ok(Some(row)),
    };
    let inspected = match inspect(dir, namespace, uid, &mut row) {
        Ok(()) => true,
        Err(error) if process_gone(&error) => return Ok(None),
        Err(_) => false,
    };
    let same_identity = match read_stat(dir, pid) {
        Ok(current) => {
            row.stat = current;
            !current.exited()
                && ProcStat {
                    state: stat.state,
                    ..current
                } == stat
        }
        Err(error) if process_gone(&error) => return Ok(None),
        Err(_) => false,
    };
    row.eligible_uid_namespace &= inspected && same_identity;
    row.interactive |= !row.eligible_uid_namespace;
    Ok(Some(row))
}

/// Recognize how the kernel reports a process that has disappeared.
pub(super) fn process_gone(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

/// Require a valid stat for the directory's PID.
fn read_stat(dir: &ProcDir<'_>, pid: u32) -> io::Result<ProcStat> {
    let stat = dir.read("stat", |path| fs::read(path))?;
    parse_process_stat(&String::from_utf8_lossy(&stat))
        .filter(|stat| stat.pid == pid)
        .ok_or_else(|| io::Error::other("invalid process stat"))
}

/// Require a bounded read before interpreting an argument or environment vector.
fn read_vector(path: &Path) -> io::Result<Vec<u8>> {
    const LIMIT: usize = 256 * 1024;
    let mut bytes = Vec::new();
    File::open(path)?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT || (!bytes.is_empty() && bytes.last() != Some(&0)) {
        return Err(io::Error::other("incomplete process vector"));
    }
    Ok(bytes)
}

/// Resolve ownership, namespace and session evidence without logging private process data.
fn inspect(
    dir: &ProcDir<'_>,
    namespace: &fs::Metadata,
    uid: u32,
    row: &mut Process,
) -> io::Result<()> {
    let ns = dir.read("ns/pid", |path| fs::metadata(path))?;
    if ns.dev() != namespace.dev() || ns.ino() != namespace.ino() {
        return Ok(());
    }
    let status = dir.read("status", |path| fs::read_to_string(path))?;
    let ids: Vec<_> = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    if ids.len() != 4
        || ids
            .iter()
            .any(|value| value.parse::<u32>().ok() != Some(uid))
    {
        return Ok(());
    }
    let args = dir.read("cmdline", read_vector)?;
    if args.is_empty() {
        return Ok(());
    }
    row.argv = args
        .strip_suffix(&[0])
        .unwrap_or(&args)
        .split(|byte| *byte == 0)
        .map(|arg| OsString::from_vec(arg.to_vec()))
        .collect();
    let cwd = dir.read("cwd", |path| fs::read_link(path))?;
    if !cwd.is_absolute() {
        return Ok(());
    }
    match cwd.canonicalize() {
        Ok(path) if path == cwd => (),
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    row.cwd = Some(cwd);
    let env = dir.read("environ", read_vector)?;
    let Ok(owner) = inherited_owner(&env) else {
        return Ok(());
    };
    row.owner = owner;
    row.cgroup = dir
        .read("cgroup", |path| fs::read_to_string(path))?
        .lines()
        .find_map(|line| line.strip_prefix(CGROUP_V2_PREFIX))
        .map(PathBuf::from);
    row.interactive = row.stat.tty != 0
        || row.argv.is_empty()
        || row.cgroup.as_ref().is_none_or(|group| {
            group.components().any(|part| {
                let name = part.as_os_str().to_string_lossy();
                name.starts_with("session-") && name.ends_with(".scope")
            })
        })
        || env
            .split(|byte| *byte == 0)
            .any(|item| item.starts_with(b"SSH_TTY="))
        || (row.program() == "codex" && !row.argv.get(1).is_some_and(|arg| arg == "exec"))
        || interactive_shell(row)
        || row.argv.iter().any(|arg| arg == "--interactive");
    row.input_pipe = pipe(dir, "fd/0")?;
    row.output_pipe = pipe(dir, "fd/1")?;
    row.eligible_uid_namespace = true;
    Ok(())
}

/// Accept at most one absolute inherited owner-record path.
pub(super) fn inherited_owner(env: &[u8]) -> io::Result<Option<PathBuf>> {
    let mut owners = env.split(|byte| *byte == 0).filter_map(|item| {
        item.strip_prefix(HELPER_OWNER_ENV.as_bytes())?
            .strip_prefix(b"=")
    });
    let Some(owner) = owners.next() else {
        return Ok(None);
    };
    let path = PathBuf::from(OsStr::from_bytes(owner));
    if owners.next().is_some() || !path.is_absolute() {
        return Err(io::Error::other("ambiguous inherited owner"));
    }
    Ok(Some(path))
}

/// Protect explicit interactive shell and terminal-session commands even without a TTY.
fn interactive_shell(row: &Process) -> bool {
    matches!(row.program(), "tmux" | "screen")
        || (matches!(
            row.program(),
            "sh" | "bash" | "dash" | "zsh" | "fish" | "ksh"
        ) && row
            .argv
            .iter()
            .skip(1)
            .take_while(|arg| *arg != "--")
            .filter_map(|arg| arg.to_str()?.strip_prefix('-'))
            .any(|flags| !flags.starts_with('-') && flags.contains('i')))
}

/// Return the exact kernel pipe object, with every other descriptor treated as absent.
fn pipe(dir: &ProcDir<'_>, fd: &str) -> io::Result<Option<PathBuf>> {
    let path = match dir.read(fd, |path| fs::read_link(path)) {
        Ok(path) => path,
        // A live process can close either descriptor. The final stat read checks its identity.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let is_pipe = path
        .to_str()
        .and_then(|name| name.strip_prefix("pipe:["))
        .and_then(|name| name.strip_suffix(']'))
        .is_some_and(|id| id.parse::<u64>().is_ok());
    Ok(is_pipe.then_some(path))
}
