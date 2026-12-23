//! Run one bounded candidate step and say what it was running when its time ran out.
use pg_worker_core::{host_command, redact};
use std::{
    ffi::OsStr,
    fs, io,
    process::{Command, Output},
    sync::mpsc,
    thread,
    time::Duration,
};

const SAMPLE: Duration = Duration::from_millis(500);
const SHOWN: usize = 200;

type Watch = Box<dyn FnOnce() -> Option<String> + Send>;

/// Capture `command` within `limit`. Its last argument must be unique to this call, because it
/// identifies the process whose children are watched. A timeout names `step`, the budget and the
/// last child command seen.
pub(super) fn capture(step: &str, command: &mut Command, limit: Duration) -> io::Result<Output> {
    capture_watched(step, command, limit, |watch| {
        thread::Builder::new().spawn(watch)
    })
}

/// [`capture`] with the watcher's thread made by `spawn`; without one the step runs unwatched.
fn capture_watched(
    step: &str,
    command: &mut Command,
    limit: Duration,
    spawn: impl FnOnce(Watch) -> io::Result<thread::JoinHandle<Option<String>>>,
) -> io::Result<Output> {
    let marker = command.get_args().last().map(OsStr::to_owned);
    let (finished, running) = mpsc::channel::<()>();
    let watcher = spawn(Box::new(move || {
        let mut last = None;
        while running.recv_timeout(SAMPLE) == Err(mpsc::RecvTimeoutError::Timeout) {
            last = marker.as_deref().and_then(child_command).or(last);
        }
        last
    }))
    .ok();
    let result = host_command::capture_with_environment(command, limit);
    drop(finished);
    let last = watcher.and_then(|watcher| watcher.join().ok()).flatten();
    result.map_err(|error| {
        if error.kind() != io::ErrorKind::TimedOut {
            return error;
        }
        let child = last.map_or_else(
            || "no child command was seen".to_owned(),
            |command| format!("last child command: `{command}`"),
        );
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{step} timed out after {}s; {child}", limit.as_secs()),
        )
    })
}

/// The newest command running under this process's child that was started with `marker`.
/// Hosts without procfs report none.
fn child_command(marker: &OsStr) -> Option<String> {
    let step = children("self").into_iter().find(|pid| {
        fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| {
            line.split(|byte| *byte == 0)
                .any(|argument| argument == marker.as_encoded_bytes())
        })
    })?;
    children(&step.to_string())
        .into_iter()
        .rev()
        .find_map(|pid| {
            let line = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let line = String::from_utf8_lossy(&line).replace('\0', " ");
            let line = redact::redact(line.trim());
            (!line.is_empty()).then(|| line.chars().take(SHOWN).collect())
        })
}

/// List the children that any thread of `process` started, oldest process ID first.
fn children(process: &str) -> Vec<u32> {
    let mut children: Vec<u32> = fs::read_dir(format!("/proc/{process}/task"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|thread| fs::read_to_string(thread.path().join("children")).ok())
        .flat_map(|list| {
            list.split_ascii_whitespace()
                .filter_map(|pid| pid.parse().ok())
                .collect::<Vec<_>>()
        })
        .collect();
    children.sort_unstable();
    children
}

#[cfg(all(test, unix))]
#[test]
/// A host that cannot make another thread still runs the step and reports its timeout.
fn a_step_runs_without_its_watcher() {
    let refused = |_: Watch| Err(io::Error::other("no thread"));
    let mut quick = Command::new("/bin/sh");
    quick.args(["-c", "printf ran"]);
    let output = capture_watched("step", &mut quick, Duration::from_secs(30), refused).unwrap();
    assert_eq!(output.stdout, b"ran");
    let mut slow = Command::new("/bin/sh");
    slow.args(["-c", "sleep 30"]);
    let error = capture_watched("step", &mut slow, Duration::from_secs(1), refused).unwrap_err();
    assert_eq!(
        error.to_string(),
        "step timed out after 1s; no child command was seen"
    );
}
