//! Run one build under a clock that counts only a build that stands still, with a hard end.
use crate::host_command;
use std::{
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

/// A build that neither prints nor uses a processor for this long has stalled. Rustc can compile
/// one large unit in silence for several minutes, so this stays well above that.
pub const IDLE: Duration = Duration::from_secs(900);
/// No build runs longer than this, whatever it still does.
pub const HARD: Duration = Duration::from_secs(3_600);
const POLL: Duration = Duration::from_millis(200);
/// The most of each output stream that is read back.
const OUTPUT_CAP: u64 = 64 * 1024 * 1024;

/// Run `command` and return its output. Printing or using a processor counts as progress, in
/// its own process group and in a compiler that works outside it for this build (the compiler
/// cache service runs rustc there): one whose `--out-dir` lies under the build's
/// `CARGO_TARGET_DIR`. The command is stopped after `idle` without progress, and at the latest
/// after `hard`. Whatever the command left running in its group is stopped when it ends.
pub fn run(command: &mut Command, idle: Duration, hard: Duration) -> io::Result<Output> {
    host_command::isolate_git(command);
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    command
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let target = build_folders(command);
    let mut child = crate::stall::spawn_retrying_with(|| command.spawn(), std::thread::sleep)?;
    let started = Instant::now();
    let mut seen = Stamp::default();
    let mut moved = started;
    let status = loop {
        match exited(&mut child) {
            Ok(true) => {
                // The leader is not reaped yet, so its group id cannot belong to another group.
                stop_group(child.id());
                break child.wait()?;
            }
            Ok(false) => {}
            Err(error) => {
                stop(&mut child, &target);
                return Err(error);
            }
        }
        let now = Instant::now();
        let stamp = Stamp::of(&child, &target, &stdout, &stderr);
        if stamp != seen {
            seen = stamp;
            moved = now;
        }
        let stopped = if now.duration_since(started) >= hard {
            Some("build limit reached")
        } else if now.duration_since(moved) >= idle {
            Some("build made no progress")
        } else {
            None
        };
        if let Some(reason) = stopped {
            stop(&mut child, &target);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("command timed out: {reason}"),
            ));
        }
        std::thread::sleep(POLL);
    };
    Ok(Output {
        status,
        stdout: read(&mut stdout)?,
        stderr: read(&mut stderr)?,
    })
}

/// What a running build has produced so far.
#[derive(Default, PartialEq)]
struct Stamp {
    stdout: u64,
    stderr: u64,
    processor: u64,
}

impl Stamp {
    fn of(
        child: &Child,
        target: &[PathBuf],
        stdout: &std::fs::File,
        stderr: &std::fs::File,
    ) -> Self {
        let length = |file: &std::fs::File| file.metadata().map_or(0, |meta| meta.len());
        Self {
            stdout: length(stdout),
            stderr: length(stderr),
            processor: processor_ticks(child.id(), target),
        }
    }
}

/// The folders the command builds into: the target and the build folder, each by its own
/// setting, else this process's.
fn build_folders(command: &Command) -> Vec<PathBuf> {
    // A compiler names its output folder by an absolute path: a relative folder is made one
    // from the command's folder, itself made absolute.
    let base = command
        .get_current_dir()
        .map(Path::to_owned)
        .or_else(|| std::env::current_dir().ok())
        .and_then(|dir| std::path::absolute(dir).ok());
    ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"]
        .into_iter()
        .filter_map(|name| {
            let named = match command.get_envs().find(|(key, _)| *key == name) {
                Some((_, value)) => value.map(PathBuf::from),
                None => std::env::var_os(name).map(PathBuf::from),
            }?;
            let folder = if named.is_absolute() {
                named
            } else {
                base.as_ref()?.join(named)
            };
            Some(without_parents(&folder))
        })
        .collect()
}

/// `path` without `.` and `..` components: a compiler names its output folder without them. A
/// `..` goes up from the real folder of what precedes it, so a link before it is followed.
fn without_parents(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                if let Ok(real) = clean.canonicalize() {
                    clean = real;
                }
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other),
        }
    }
    clean
}

/// Processor time, in clock ticks, of every process of the command's group and of every
/// compiler of this user that writes under `target`, counting the children already waited for.
#[cfg(target_os = "linux")]
fn processor_ticks(group: u32, target: &[PathBuf]) -> u64 {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
        })
        .filter_map(|entry| {
            let text = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            // Fields after the closing bracket of the name: state, parent, group, session,
            // terminal, terminal group, flags, four fault counts, then the four times.
            let fields: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
            let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
            let counts = number(2)? == u64::from(group)
                || target
                    .iter()
                    .any(|folder| compiles_into(&entry.path(), folder));
            counts.then(|| (11..=14).filter_map(number).sum::<u64>())
        })
        .sum()
}

/// Whether the process at `proc_dir` is of this user and runs with an `--out-dir` under `target`.
#[cfg(target_os = "linux")]
fn compiles_into(proc_dir: &Path, target: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: `geteuid` only reads the process's credentials.
    let own =
        std::fs::metadata(proc_dir).is_ok_and(|meta| meta.uid() == unsafe { libc::geteuid() });
    let Ok(line) = std::fs::read(proc_dir.join("cmdline")) else {
        return false;
    };
    let args: Vec<&[u8]> = line.split(|byte| *byte == 0).collect();
    let under = |dir: &[u8]| {
        use std::os::unix::ffi::OsStrExt;
        Path::new(std::ffi::OsStr::from_bytes(dir)).starts_with(target)
    };
    own && args.iter().enumerate().any(|(index, arg)| {
        arg.strip_prefix(b"--out-dir=").is_some_and(under)
            || (*arg == b"--out-dir" && args.get(index + 1).is_some_and(|dir| under(dir)))
    })
}

/// Off Linux no processor time is read: only output counts as progress.
#[cfg(not(target_os = "linux"))]
fn processor_ticks(_group: u32, _target: &[PathBuf]) -> u64 {
    0
}

/// Stop what is left of the command's group.
fn stop_group(_group: u32) {
    #[cfg(unix)]
    // SAFETY: this process placed its child in a group of its own.
    unsafe {
        libc::killpg(_group as i32, libc::SIGKILL);
    }
}

/// Whether the leader has ended, without reaping it.
#[cfg(unix)]
fn exited(child: &mut Child) -> io::Result<bool> {
    // SAFETY: a zeroed `siginfo_t` is a valid value; `waitid` with `WNOWAIT` only reports the
    // state of this process's own child and leaves it waitable.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let found = libc::waitid(
            libc::P_PID,
            child.id(),
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        if found != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.si_pid() != 0)
    }
}

#[cfg(not(unix))]
fn exited(child: &mut Child) -> io::Result<bool> {
    child.try_wait().map(|status| status.is_some())
}

/// Stop the command, its group and the compilers that work outside the group for its folders:
/// nothing of the build still runs when this returns.
fn stop(child: &mut Child, target: &[PathBuf]) {
    stop_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
    stop_outside(target);
}

/// Kill every compiler of this user that writes under `target`, and wait until each has ended.
#[cfg(target_os = "linux")]
fn stop_outside(target: &[PathBuf]) {
    let signal = |pid: u32, signal: i32| {
        // SAFETY: `compiles_into` found the first of these as one of this user's compilers; the
        // others are its descendants (a linker it started).
        unsafe {
            libc::kill(pid as i32, signal);
        }
    };
    // Every process found is stopped first, and the search repeats until it finds no new one: a
    // stopped process starts nothing, so nothing can escape the kill that follows.
    let mut pids: Vec<u32> = Vec::new();
    for _ in 0..20 {
        let found: Vec<u32> = std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let pid = entry.file_name().to_string_lossy().parse::<u32>().ok()?;
                target
                    .iter()
                    .any(|folder| compiles_into(&entry.path(), folder))
                    .then_some(pid)
            })
            .chain(pids.iter().copied())
            .collect();
        let all = with_descendants(found);
        let fresh: Vec<u32> = all.iter().copied().filter(|p| !pids.contains(p)).collect();
        if fresh.is_empty() {
            break;
        }
        for pid in &fresh {
            signal(*pid, libc::SIGSTOP);
        }
        pids.extend(fresh);
    }
    for pid in &pids {
        signal(*pid, libc::SIGKILL);
    }
    let running = |pid: &u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|text| {
            !text
                .rsplit_once(") ")
                .is_some_and(|rest| rest.1.starts_with('Z'))
        })
    };
    let until = Instant::now() + Duration::from_secs(5);
    while pids.iter().any(running) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `pids` and every process below them, by parent.
#[cfg(target_os = "linux")]
fn with_descendants(mut pids: Vec<u32>) -> Vec<u32> {
    let parents: Vec<(u32, u32)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_string_lossy().parse::<u32>().ok()?;
            let text = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            let parent = text.rsplit_once(')')?.1.split_whitespace().nth(1)?;
            Some((pid, parent.parse().ok()?))
        })
        .collect();
    let mut seen = 0;
    while seen < pids.len() {
        let parent = pids[seen];
        seen += 1;
        for (pid, _) in parents.iter().filter(|(_, up)| *up == parent) {
            if !pids.contains(pid) {
                pids.push(*pid);
            }
        }
    }
    pids
}

#[cfg(not(target_os = "linux"))]
fn stop_outside(_target: &[PathBuf]) {}

fn read(file: &mut std::fs::File) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(OUTPUT_CAP).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(all(test, unix))]
#[path = "build_clock_tests.rs"]
mod tests;
