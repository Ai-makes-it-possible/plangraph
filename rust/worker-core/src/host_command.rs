//! Bounded host commands with isolated Git environment and file-backed output.
use std::{
    fs::File,
    io::{self, Read, Seek},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

/// Bind a finite input source or give the child immediate EOF.
pub fn child_stdin(command: &mut Command, input: Option<Stdio>) -> &mut Command {
    command.stdin(input.unwrap_or_else(Stdio::null))
}

/// Build a bounded SSH route from an ASCII host/alias or IP, optionally prefixed by a user.
pub fn ssh(destination: &str) -> io::Result<Command> {
    fn name(value: &str) -> bool {
        !value.is_empty()
            && value.len() <= 255
            && value.as_bytes()[0].is_ascii_alphanumeric()
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }
    let hostname = match destination.split_once('@') {
        Some((user, host)) if name(user) => host,
        Some(_) => return Err(io::Error::other("invalid SSH route")),
        None => destination,
    };
    let ip = hostname
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(hostname);
    if !name(hostname) && ip.parse::<std::net::Ipv6Addr>().is_err() {
        return Err(io::Error::other("invalid SSH route"));
    }
    let mut command = Command::new("ssh");
    command.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        "--",
        destination,
    ]);
    Ok(command)
}

/// A distribution name is passed through the Windows SSH default shell.
pub fn valid_wsl_distro(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || b"._".contains(byte))
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Build WSL guest argv up to the program, with PATH set before the guest looks up the tool.
pub fn wsl_exec(distro: &str, path: Option<&str>) -> io::Result<Vec<String>> {
    if !valid_wsl_distro(distro) {
        return Err(io::Error::other("invalid WSL distribution"));
    }
    let mut args = Vec::from(["wsl.exe", "--distribution", distro, "--exec"].map(str::to_owned));
    if let Some(path) = path {
        // SSH joins the arguments for the Windows shell. Accept only plain absolute guest paths.
        if !valid_wsl_path(path) {
            return Err(io::Error::other("invalid WSL PATH"));
        }
        args.extend(["/usr/bin/env".into(), format!("PATH={path}")]);
    }
    Ok(args)
}

/// Check the absolute guest paths accepted by the WSL shell transport.
pub(crate) fn valid_wsl_path(path: &str) -> bool {
    path.split(':').all(|dir| {
        dir.starts_with('/')
            && dir
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_./+-".contains(&byte))
    })
}

pub fn isolate_git(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    child_stdin(command.env("GIT_TERMINAL_PROMPT", "0"), None);
}
pub fn output(command: &mut Command, timeout: Duration) -> io::Result<Vec<u8>> {
    output_before(command, timeout, None)
}

/// A host probe with its usual operation cap and an optional absolute work cutoff.
pub fn output_before(
    command: &mut Command,
    timeout: Duration,
    work: Option<Instant>,
) -> io::Result<Vec<u8>> {
    output_file_before(command, timeout, work, read_bounded)
}

/// Consume successful file-backed output without loading the whole payload in memory.
pub fn output_file(
    command: &mut Command,
    timeout: Duration,
    decode: impl FnOnce(File) -> io::Result<()>,
) -> io::Result<()> {
    output_file_before(command, timeout, None, decode)
}

/// Apply the deadline before reading the captured output.
pub(crate) fn output_file_before<T>(
    command: &mut Command,
    timeout: Duration,
    work: Option<Instant>,
    decode: impl FnOnce(File) -> io::Result<T>,
) -> io::Result<T> {
    let mut stdout = tempfile::tempfile()?;
    isolate_git(command);
    command.stdout(stdout.try_clone()?).stderr(Stdio::null());
    let window = work.map(|end| {
        let end = end.min(Instant::now() + timeout);
        (end, end)
    });
    run_bounded(
        command,
        Some(timeout),
        window,
        &mut false,
        false,
        |status| {
            if status.success() {
                stdout.rewind()?;
                decode(stdout)
            } else if ended_by_timeout(status) {
                Err(io::Error::new(io::ErrorKind::TimedOut, "command timed out"))
            } else {
                Err(io::Error::other("command failed"))
            }
        },
    )
}

/// Whether `timeout` ended the command: its own exit status, the status a transport passes on for
/// a command killed with `--signal=KILL`, or the kill signal itself when no transport lies between.
fn ended_by_timeout(status: std::process::ExitStatus) -> bool {
    const TIMED_OUT: i32 = 124;
    const KILLED: i32 = 137;
    #[cfg(unix)]
    let signalled = std::os::unix::process::ExitStatusExt::signal(&status) == Some(9);
    #[cfg(not(unix))]
    let signalled = false;
    matches!(status.code(), Some(TIMED_OUT | KILLED)) || signalled
}

/// Run one command within the supplied deadline and preserve its exit status.
pub fn capture(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    capture_before(command, timeout, None)
}

/// [`capture`] with an absolute cutoff, `work`: what is left of it is worked out directly
/// before the start, and no call has longer than `timeout`.
pub fn capture_before(
    command: &mut Command,
    timeout: Duration,
    work: Option<Instant>,
) -> io::Result<Output> {
    isolate_git(command);
    let latest = Instant::now() + timeout;
    capture_with_environment_until(command, work.map_or(latest, |end| end.min(latest)))
}

/// Capture an adapter command within its deadline, preserving caller environment and stdin.
pub fn capture_with_environment(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    capture_output(
        command,
        Some(timeout),
        None,
        CaptureLimit::Exact(1024 * 1024),
    )
}

/// Preserve the environment and return up to `bytes` from each stream without an overflow error.
pub fn capture_with_output_prefix(
    command: &mut Command,
    timeout: Duration,
    bytes: usize,
) -> io::Result<Output> {
    capture_output(command, Some(timeout), None, CaptureLimit::Prefix(bytes))
}

/// Use a command-specific stdout budget while retaining the default stderr budget.
pub fn capture_with_stdout_limit(
    command: &mut Command,
    timeout: Duration,
    stdout_limit: usize,
) -> io::Result<Output> {
    isolate_git(command);
    capture_output(
        command,
        Some(timeout),
        None,
        CaptureLimit::Exact(stdout_limit),
    )
}

/// Run a bounded tool step with its prepared environment and report complete output.
pub fn capture_task(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    capture_output(command, Some(timeout), None, CaptureLimit::Unlimited)
}

/// Capture bounded streams before an absolute deadline, retaining caller stdin.
pub fn capture_with_stdin(command: &mut Command, deadline: Instant) -> io::Result<Output> {
    capture_with_environment_until(command, deadline)
}

/// Preserve caller stdin and stream both output channels until the command ends.
pub fn stream_until(
    command: &mut Command,
    deadline: Instant,
) -> io::Result<std::process::ExitStatus> {
    command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    run_bounded(
        command,
        None,
        Some((deadline, deadline)),
        &mut false,
        false,
        Ok,
    )
}

/// Preserve caller environment and stdin, with one deadline for process start and exit.
pub fn capture_with_environment_until(
    command: &mut Command,
    deadline: Instant,
) -> io::Result<Output> {
    capture_with_environment_limit_until(command, deadline, 1024 * 1024)
}

/// Capture a prepared command with an absolute deadline and a caller-specific stdout limit.
pub fn capture_with_environment_limit_until(
    command: &mut Command,
    deadline: Instant,
    stdout_limit: usize,
) -> io::Result<Output> {
    capture_output(
        command,
        None,
        Some((deadline, deadline)),
        CaptureLimit::Exact(stdout_limit),
    )
}

#[derive(Clone, Copy)]
enum CaptureLimit {
    Exact(usize),
    Prefix(usize),
    Unlimited,
}

/// Capture both streams using the caller's timeout and output budget.
fn capture_output(
    command: &mut Command,
    timeout: Option<Duration>,
    window: Option<(Instant, Instant)>,
    stdout_limit: CaptureLimit,
) -> io::Result<Output> {
    let stdout = tempfile::tempfile()?;
    let stderr = tempfile::tempfile()?;
    command
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?);
    run_bounded(command, timeout, window, &mut false, false, |status| {
        Ok(Output {
            status,
            stdout: read_output(stdout, stdout_limit)?,
            stderr: read_output(
                stderr,
                match stdout_limit {
                    CaptureLimit::Exact(_) => CaptureLimit::Exact(1024 * 1024),
                    other => other,
                },
            )?,
        })
    })
}

/// Read the command output up to its declared limit, if any.
fn read_output(mut file: File, limit: CaptureLimit) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    match limit {
        CaptureLimit::Exact(limit) => {
            file.take((limit as u64).saturating_add(1))
                .read_to_end(&mut bytes)?;
            if bytes.len() > limit {
                return Err(io::Error::other("command output too large"));
            }
        }
        CaptureLimit::Prefix(limit) => {
            file.take(limit as u64).read_to_end(&mut bytes)?;
        }
        CaptureLimit::Unlimited => {
            file.read_to_end(&mut bytes)?;
        }
    }
    Ok(bytes)
}

/// Keep caller stdin. The window gives the latest spawn and completion instants.
pub fn capture_until<T>(
    command: &mut Command,
    window: Option<(Instant, Instant)>,
    started: &mut bool,
    preserve_group: bool,
    decode: impl FnOnce(Output) -> io::Result<T>,
) -> io::Result<T> {
    capture_until_with(command, window, started, preserve_group, false, decode)
}

/// Like `capture_until`, and the decoder also gets the first bytes of the command's stderr.
pub fn capture_until_keeping_stderr<T>(
    command: &mut Command,
    window: Option<(Instant, Instant)>,
    started: &mut bool,
    preserve_group: bool,
    decode: impl FnOnce(Output) -> io::Result<T>,
) -> io::Result<T> {
    capture_until_with(command, window, started, preserve_group, true, decode)
}

fn capture_until_with<T>(
    command: &mut Command,
    window: Option<(Instant, Instant)>,
    started: &mut bool,
    preserve_group: bool,
    keep_stderr: bool,
    decode: impl FnOnce(Output) -> io::Result<T>,
) -> io::Result<T> {
    let mut stdout = tempfile::tempfile()?;
    let stderr = if keep_stderr {
        Some(tempfile::tempfile()?)
    } else {
        None
    };
    command.stdout(stdout.try_clone()?);
    match &stderr {
        Some(file) => command.stderr(file.try_clone()?),
        None => command.stderr(Stdio::null()),
    };
    run_bounded(command, None, window, started, preserve_group, |status| {
        let bytes = if preserve_group {
            read_bounded(stdout)?
        } else {
            // Ready/snapshot have no fixed payload contract. Read only the completed file extent.
            stdout.rewind()?;
            let extent = stdout.metadata()?.len();
            let mut bytes = Vec::new();
            stdout.take(extent).read_to_end(&mut bytes)?;
            bytes
        };
        let kept = match stderr {
            Some(file) => read_output(file, CaptureLimit::Prefix(4096))?,
            None => Vec::new(),
        };
        decode(Output {
            status,
            stdout: bytes,
            stderr: kept,
        })
    })
}

fn run_bounded<T>(
    command: &mut Command,
    timeout: Option<Duration>,
    window: Option<(Instant, Instant)>,
    started: &mut bool,
    preserve_group: bool,
    finish: impl FnOnce(std::process::ExitStatus) -> io::Result<T>,
) -> io::Result<T> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let expired = || io::Error::new(io::ErrorKind::TimedOut, "command timed out");
    let mut child = crate::stall::spawn_retrying_with(
        || {
            if window.is_some_and(|(spawn, _)| Instant::now() >= spawn) {
                return Err(expired());
            }
            command.spawn()
        },
        |pause| {
            std::thread::sleep(window.map_or(pause, |(spawn, _)| {
                pause.min(spawn.saturating_duration_since(Instant::now()))
            }))
        },
    )?;
    *started = true;
    let end = window
        .map(|(_, end)| end)
        .or_else(|| timeout.map(|cap| Instant::now() + cap));
    let status = if let Some(end) = end {
        loop {
            if window.is_some() && Instant::now() >= end {
                break Err(expired());
            }
            match poll_child(&mut child, preserve_group) {
                Ok(None) if Instant::now() < end => std::thread::sleep(
                    Duration::from_millis(25).min(end.saturating_duration_since(Instant::now())),
                ),
                Ok(None) => break Err(expired()),
                Ok(Some(status)) => break Ok(status),
                Err(error) => break Err(error),
            }
        }
    } else {
        child.wait().map(Some)
    };
    let kill_group = |child: &mut std::process::Child| {
        #[cfg(unix)]
        // SAFETY: this process placed its child in an isolated process group.
        unsafe {
            libc::killpg(child.id() as i32, libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    if !preserve_group || status.is_err() {
        kill_group(&mut child);
    }
    let result = finish(match status? {
        Some(status) => status,
        None => child.wait()?,
    });
    if preserve_group && result.is_err() {
        kill_group(&mut child);
    }
    result
}

/// Preserve the Linux leader until the caller has cleaned its isolated process group.
fn poll_child(
    child: &mut std::process::Child,
    _preserve_group: bool,
) -> io::Result<Option<Option<std::process::ExitStatus>>> {
    #[cfg(target_os = "linux")]
    if !_preserve_group {
        return crate::run::group_unix::leader_exited(child).map(|done| done.then_some(None));
    }
    child.try_wait().map(|status| status.map(Some))
}

fn read_bounded(file: File) -> io::Result<Vec<u8>> {
    read_output(file, CaptureLimit::Exact(1024 * 1024))
}

#[cfg(test)]
#[path = "host_command_tests.rs"]
mod tests;
