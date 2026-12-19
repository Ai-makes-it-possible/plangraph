//! `gh` as `wait ci` runs it: bounded by the time left, named by its first error line on failure.
use crate::wait::{nap, Deadline};
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

const GH_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const GH_TIMED_OUT: &str = "gh timed out";

/// Run `gh` through the deadline, with a separate maximum for a single request.
pub(crate) fn gh(args: &[String], deadline: Deadline) -> Result<String, String> {
    let mut command = Command::new("gh");
    command.args(args);
    let (status, text, stderr) = run_limited(command, deadline.cap(GH_TIMEOUT))?;
    if status.success() {
        Ok(text)
    } else {
        Err(gh_failure(&stderr))
    }
}

/// A failed `gh` named by the first line of its error output (gh lists more detail after it).
pub(super) fn gh_failure(stderr: &str) -> String {
    match stderr.lines().map(str::trim).find(|line| !line.is_empty()) {
        Some(line) => format!(
            "gh request failed: {}",
            line.chars().take(200).collect::<String>()
        ),
        None => "gh request failed".into(),
    }
}

/// Signal the child and its Unix process group, then reap away from the wait's return path.
fn stop(mut child: Child) {
    #[cfg(unix)]
    // SAFETY: the unreaped child was spawned as the leader of its own process group.
    unsafe {
        libc::killpg(child.id() as i32, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = child.kill();
    if matches!(child.try_wait(), Ok(None)) {
        let _ = std::thread::Builder::new().spawn(move || child.wait());
    }
}

/// Start the command without waiting indefinitely for its exec handshake. The launcher owns
/// cleanup until a synchronous handoff gives the waiting thread the child.
fn launch(mut command: Command, deadline: Deadline) -> Result<Child, String> {
    if deadline.remaining().is_zero() {
        return Err(GH_TIMED_OUT.into());
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let (sender, receiver) = mpsc::sync_channel(0);
    std::thread::Builder::new()
        .spawn(move || {
            if deadline.remaining().is_zero() {
                return;
            }
            if let Err(mpsc::SendError(Ok(child))) = sender.send(command.spawn()) {
                stop(child);
            }
        })
        .map_err(|_| "cannot start gh launcher".to_string())?;
    let result = deadline.receive(&receiver);
    drop(receiver);
    match result {
        Ok(Ok(child)) if deadline.remaining().is_zero() => {
            stop(child);
            Err(GH_TIMED_OUT.into())
        }
        Err(RecvTimeoutError::Timeout) => Err(GH_TIMED_OUT.into()),
        Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) if deadline.remaining().is_zero() => {
            Err(GH_TIMED_OUT.into())
        }
        Ok(result) => result.map_err(|_| "cannot execute gh".into()),
        Err(RecvTimeoutError::Disconnected) => Err("gh launcher exited".into()),
    }
}

/// Read `pipe` to its end on a thread; the receiver gets the text (never awaited past a limit).
fn drain(
    mut pipe: impl Read + Send + 'static,
) -> std::sync::mpsc::Receiver<std::io::Result<String>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = sender.send(pipe.read_to_string(&mut text).map(|_| text));
    });
    receiver
}

/// Run `command` through one deadline across startup, process exit and pipe reads.
pub(super) fn run_limited(
    command: Command,
    deadline: Deadline,
) -> Result<(ExitStatus, String, String), String> {
    let mut child = launch(command, deadline)?;
    let receiver = drain(child.stdout.take().ok_or("no gh stdout")?);
    let errors = drain(child.stderr.take().ok_or("no gh stderr")?);
    // Keep the leader unreaped until stdout closes, so its group remains available for cleanup
    // even if a descendant holding that pipe outlives the leader.
    let text = match deadline.receive(&receiver) {
        Ok(Ok(text)) => text,
        result => {
            stop(child);
            return Err(match result {
                Ok(Err(error)) => error.to_string(),
                _ => GH_TIMED_OUT.into(),
            });
        }
    };
    let status = loop {
        if deadline.remaining().is_zero() {
            stop(child);
            return Err(GH_TIMED_OUT.into());
        }
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        std::thread::sleep(nap(deadline.limit(), deadline.elapsed()));
    };
    let stderr = if status.success() {
        String::new()
    } else {
        deadline
            .receive(&errors)
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    };
    Ok((status, text, stderr))
}
