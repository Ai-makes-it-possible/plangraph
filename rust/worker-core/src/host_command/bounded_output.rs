//! File-backed command output and exit-status handling.
use super::{isolate_git, read_bounded, run_bounded};
use std::{
    fs::File,
    io::{self, Seek},
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

/// Apply the deadline before reading output from an ordinary host command.
pub(crate) fn output_file_before<T>(
    command: &mut Command,
    timeout: Duration,
    work: Option<Instant>,
    decode: impl FnOnce(File) -> io::Result<T>,
) -> io::Result<T> {
    output_file_with_failure(command, timeout, work, decode, |_| {
        io::Error::other("command failed")
    })
}

/// Read a transport command whose destination explicitly runs GNU timeout.
pub(crate) fn output_before_remote_timeout(
    command: &mut Command,
    timeout: Duration,
    work: Instant,
) -> io::Result<Vec<u8>> {
    output_file_with_failure(
        command,
        timeout,
        Some(work),
        read_bounded,
        |status| match status.code() {
            Some(124 | 137) => io::Error::new(io::ErrorKind::TimedOut, "command timed out"),
            _ => io::Error::other("command failed"),
        },
    )
}

/// Share bounds and stdout handling while letting the caller interpret a failed exit status.
fn output_file_with_failure<T>(
    command: &mut Command,
    timeout: Duration,
    work: Option<Instant>,
    decode: impl FnOnce(File) -> io::Result<T>,
    failed: impl FnOnce(ExitStatus) -> io::Error,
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
            } else {
                Err(failed(status))
            }
        },
    )
}
