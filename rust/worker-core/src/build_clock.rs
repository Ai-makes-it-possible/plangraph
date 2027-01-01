//! Run one build under a clock that counts only a build that stands still, with a hard end.
use crate::host_command;
use std::{
    io::{self, Read, Seek},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

/// A build that neither prints nor uses a processor for this long has stalled.
pub const IDLE: Duration = Duration::from_secs(300);
/// No build runs longer than this, whatever it still does.
pub const HARD: Duration = Duration::from_secs(3_600);
const POLL: Duration = Duration::from_millis(200);
/// The most of each output stream that is read back.
const OUTPUT_CAP: u64 = 64 * 1024 * 1024;

/// Run `command` and return its output. Printing or using a processor counts as progress; the
/// command is stopped after `idle` without progress, and at the latest after `hard`.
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
    let mut child = crate::stall::spawn_retrying_with(|| command.spawn(), std::thread::sleep)?;
    let started = Instant::now();
    let mut seen = Stamp::default();
    let mut moved = started;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let now = Instant::now();
        let stamp = Stamp::of(&child, &stdout, &stderr);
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
            stop(&mut child);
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
    fn of(child: &Child, stdout: &std::fs::File, stderr: &std::fs::File) -> Self {
        let length = |file: &std::fs::File| file.metadata().map_or(0, |meta| meta.len());
        Self {
            stdout: length(stdout),
            stderr: length(stderr),
            processor: processor_ticks(child.id()),
        }
    }
}

/// Processor time, in clock ticks, of every process of the command's group, counting the
/// children it has already waited for.
#[cfg(target_os = "linux")]
fn processor_ticks(group: u32) -> u64 {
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
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("stat")).ok())
        .filter_map(|text| {
            // Fields after the closing bracket of the name: state, parent, group, session,
            // terminal, terminal group, flags, four fault counts, then the four times.
            let fields: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
            let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
            (number(2)? == u64::from(group)).then(|| (11..=14).filter_map(number).sum::<u64>())
        })
        .sum()
}

#[cfg(not(target_os = "linux"))]
fn processor_ticks(_group: u32) -> u64 {
    0
}

fn stop(child: &mut Child) {
    #[cfg(unix)]
    // SAFETY: this process placed its child in a group of its own.
    unsafe {
        libc::killpg(child.id() as i32, libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn read(file: &mut std::fs::File) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(OUTPUT_CAP).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(all(test, unix))]
#[path = "build_clock_tests.rs"]
mod tests;
