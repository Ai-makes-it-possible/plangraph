//! Process-specific Linux inventory and exact identity evidence for signalling.
use super::{arguments, probes, Policy};
use crate::disk_runtime::vanished;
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
        let dir = entry.path();
        let Some(stat) = read_stat(&dir, pid)? else {
            continue;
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
        if !stat.exited() && pid > 1 {
            let Some(own_user) = owned_by(fs::metadata(&dir), uid) else {
                continue;
            };
            if own_user {
                let _ = inspect(&dir, &namespace, uid, &mut row);
                let Some(current) = read_stat(&dir, pid)? else {
                    continue;
                };
                if current.exited()
                    || current.start != stat.start
                    || current.group != stat.group
                    || current.parent != stat.parent
                    || current.session != stat.session
                    || current.tty != stat.tty
                {
                    row.stat = current;
                    row.eligible_uid_namespace = false;
                    row.interactive = true;
                }
            }
        }
        processes.insert(pid, row);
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

/// Whether the process folder belongs to `uid`; `None` when the process ended since its stat.
pub(super) fn owned_by(read: io::Result<fs::Metadata>, uid: u32) -> Option<bool> {
    match read {
        Err(error) if vanished(&error) => None,
        read => Some(read.is_ok_and(|meta| meta.uid() == uid)),
    }
}

/// Distinguish definite disappearance from an unreadable identity or partial proc mount.
fn read_stat(dir: &Path, pid: u32) -> io::Result<Option<ProcStat>> {
    stat_from(fs::read(dir.join("stat")), pid)
}

/// Read the outcome of one stat read: a process that ended is no row, any other error stops the pass.
fn stat_from(read: io::Result<Vec<u8>>, pid: u32) -> io::Result<Option<ProcStat>> {
    match read {
        Ok(stat) => parse_process_stat(&String::from_utf8_lossy(&stat))
            .filter(|stat| stat.pid == pid)
            .map(Some)
            .ok_or_else(|| io::Error::other("invalid process stat")),
        Err(error) if vanished(&error) => Ok(None),
        Err(error) => Err(error),
    }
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
fn inspect(dir: &Path, namespace: &fs::Metadata, uid: u32, row: &mut Process) -> io::Result<()> {
    let ns = fs::metadata(dir.join("ns/pid"))?;
    if ns.dev() != namespace.dev() || ns.ino() != namespace.ino() {
        return Err(io::Error::other("different PID namespace"));
    }
    let status = fs::read_to_string(dir.join("status"))?;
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
        return Err(io::Error::other("ambiguous process UID"));
    }
    let args = read_vector(&dir.join("cmdline"))?;
    if args.is_empty() {
        return Err(io::Error::other("process argument vector unavailable"));
    }
    row.argv = args
        .strip_suffix(&[0])
        .unwrap_or(&args)
        .split(|byte| *byte == 0)
        .map(|arg| OsString::from_vec(arg.to_vec()))
        .collect();
    let cwd = fs::read_link(dir.join("cwd"))?;
    row.cwd = Some(match probes::removed_cwd(&std::env::temp_dir(), &cwd) {
        Some(probe) => probe,
        None if cwd.is_absolute() && cwd.canonicalize()? == cwd => cwd,
        None => return Err(io::Error::other("noncanonical working directory")),
    });
    let env = read_vector(&dir.join("environ"))?;
    row.owner = inherited_owner(&env)?;
    row.cgroup = fs::read_to_string(dir.join("cgroup"))?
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
    row.input_pipe = pipe(dir, "0");
    row.output_pipe = pipe(dir, "1");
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
fn pipe(dir: &Path, fd: &str) -> Option<PathBuf> {
    let path = fs::read_link(dir.join("fd").join(fd)).ok()?;
    let name = path
        .as_os_str()
        .to_str()?
        .strip_prefix("pipe:[")?
        .strip_suffix(']')?;
    name.parse::<u64>().ok().map(|_| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel answers ESRCH for a process that ends between the open and the read.
    #[test]
    fn a_process_that_ends_during_the_read_is_no_row() {
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let mut stat = File::open(format!("/proc/{}/stat", child.id())).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        let mut bytes = Vec::new();
        let read = stat.read_to_end(&mut bytes).map(|_| bytes);
        assert_eq!(read.as_ref().unwrap_err().raw_os_error(), Some(libc::ESRCH));
        assert!(stat_from(read, child.id()).unwrap().is_none());
        // Gone before the open answers ENOENT.
        let gone = Err(io::Error::from_raw_os_error(libc::ENOENT));
        assert!(stat_from(gone, child.id()).unwrap().is_none());
        let denied = Err(io::Error::from_raw_os_error(libc::EACCES));
        assert!(stat_from(denied, child.id()).is_err());
    }
}
