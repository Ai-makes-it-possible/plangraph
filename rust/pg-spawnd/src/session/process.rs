use std::{
    io::{self, Read, Seek, Write},
    os::unix::process::CommandExt,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) const SHARED_SLICE: &str = "app.slice";

/// A lazy Fleet daemon startup must inherit a host scope, even when its caller
/// is running inside a writer or reviewer scope.
pub(super) fn background_command(program: &str, args: &[&str], managed: bool) -> Command {
    if managed {
        let mut command = Command::new("systemd-run");
        command
            .args(["--user", "--scope", "--quiet", "--collect"])
            .arg(format!("--slice={SHARED_SLICE}"))
            .args(["--", program])
            .args(args);
        return command;
    }
    let mut command = Command::new(program);
    command.args(args);
    // SAFETY: setsid is async-signal-safe and changes only the forked child.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}

pub(super) fn capture(
    command: &mut Command,
    input: Option<&[u8]>,
    timeout: Duration,
) -> io::Result<Output> {
    // The SSH exchange carries both input and output and inherits the caller's
    // environment. File-backed stdio bounds the wait even if a peer holds a descriptor.
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let stdin = if let Some(bytes) = input {
        let mut stdin = tempfile::tempfile()?;
        stdin.write_all(bytes)?;
        stdin.rewind()?;
        Stdio::from(stdin)
    } else {
        Stdio::inherit()
    };
    let mut child = command
        .stdin(stdin)
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "command timed out"));
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    };
    stdout.rewind()?;
    stderr.rewind()?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    stdout.read_to_end(&mut out)?;
    stderr.read_to_end(&mut err)?;
    Ok(Output {
        status,
        stdout: out,
        stderr: err,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleet_shared_daemon_bootstrap_has_an_independent_session_without_systemd() {
        let output = background_command("sh", &["-c", "echo $$; ps -o sid= -p $$"], false)
            .output()
            .unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).unwrap();
        let ids: Vec<_> = stdout.split_whitespace().collect();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], ids[1]);
    }

    #[test]
    fn fleet_shared_daemon_bootstrap_uses_a_sibling_systemd_slice() {
        let command = background_command("claude", &["--bg", "fixture"], true);
        assert_eq!(command.get_program(), "systemd-run");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "--slice=app.slice",
                "--",
                "claude",
                "--bg",
                "fixture",
            ]
        );
    }
}
