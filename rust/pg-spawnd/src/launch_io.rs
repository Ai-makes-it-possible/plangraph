//! Capture an adapter reply without leaving readers attached to escaped descendants.
use std::{
    io::{self, Read, Write},
    os::fd::AsRawFd,
    process::{Child, Output},
    time::{Duration, Instant},
};

/// Own all three pipes until the adapter exits or the capture deadline expires.
pub(super) fn capture(mut child: Child, request: &[u8], timeout: Duration) -> io::Result<Output> {
    let result = exchange(&mut child, request, timeout);
    if result.is_err() {
        kill_group(&child);
        let _ = child.wait();
    }
    result
}

/// Put all three parent ends in nonblocking mode so the daemon can close them on time.
fn nonblocking(fd: &impl AsRawFd) -> io::Result<()> {
    let fd = fd.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn kill_group(child: &Child) {
    unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
}

fn timeout_error() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "launch adapter timed out")
}

/// Drain each stream under the child deadline and a short post-exit EOF deadline.
fn exchange(child: &mut Child, request: &[u8], timeout: Duration) -> io::Result<Output> {
    let mut input = child.stdin.take();
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    nonblocking(input.as_ref().expect("piped adapter stdin"))?;
    nonblocking(out.as_ref().expect("piped adapter stdout"))?;
    nonblocking(err.as_ref().expect("piped adapter stderr"))?;
    let mut sent = 0;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut status = None;
    let mut deadline = Instant::now() + timeout;
    loop {
        if status.is_none() {
            if let Some(exited) = child.try_wait()? {
                status = Some(exited);
                input = None;
                kill_group(child);
                deadline = Instant::now() + Duration::from_secs(1);
            }
        }
        if let Some(status) = status.filter(|_| out.is_none() && err.is_none()) {
            return Ok(Output {
                status,
                stdout,
                stderr,
            });
        }
        if Instant::now() >= deadline {
            return Err(timeout_error());
        }
        let wrote = write_request(&mut input, request, &mut sent)?;
        let read_out = read_chunk(&mut out, &mut stdout, super::MAX_ADAPTER_BYTES + 1)?;
        let read_err = read_chunk(&mut err, &mut stderr, 8192)?;
        if !wrote && !read_out && !read_err {
            std::thread::sleep(
                Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}

/// Send one portion of the request and close stdin at EOF.
fn write_request(
    input: &mut Option<impl Write>,
    request: &[u8],
    sent: &mut usize,
) -> io::Result<bool> {
    let Some(writer) = input else {
        return Ok(false);
    };
    match writer.write(&request[*sent..]) {
        Ok(count) => {
            *sent += count;
            if count == 0 || *sent == request.len() {
                input.take();
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
            input.take();
            Ok(true)
        }
        Err(error) if transient(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Drain excess data without retaining more than the protocol allows.
fn read_chunk(pipe: &mut Option<impl Read>, kept: &mut Vec<u8>, cap: usize) -> io::Result<bool> {
    let Some(reader) = pipe else {
        return Ok(false);
    };
    let mut bytes = [0; 8192];
    match reader.read(&mut bytes) {
        Ok(0) => {
            pipe.take();
            Ok(true)
        }
        Ok(count) => {
            kept.extend_from_slice(&bytes[..count.min(cap.saturating_sub(kept.len()))]);
            Ok(true)
        }
        Err(error) if transient(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

fn transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::tests::script;
    use serde_json::json;
    use std::time::Duration;

    /// A mount-configured spec must use the host's admitted Rust build target.
    #[test]
    fn launch_spec_uses_rust_admission_with_build_mounts() {
        use std::{io::Write, process::Stdio};

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("admitted");
        let helper = dir.path().join("pg-spawnd");
        let pin = pg_worker_core::cargo_build_target::Placement::legacy(dir.path().into());
        pg_worker_core::executable_test_support::write_private_executable(
            &helper,
            format!(
                "#!/bin/sh\ntest \"$*\" = 'host build-target --pin' || exit 9\ntouch '{}'\nprintf '%s' \"$PLANGRAPH_ADMITTED_CARGO_TARGET\"\n",
                marker.display(),
            ),
        );
        let request = json!({
            "run_id": "run-11111111111111111111111111111111", "job_id":"fixture",
            "role":"review", "dry_run":true, "leg":{"id":"opencode-go-muse-ember","harness":"opencode"},
            "card":{"review_parts":true,"diff_ref":{"repo_id":"review-part"}},
            "writer_families":["openai"], "prompt":"Review the assigned evidence.",
            "cwd":dir.path(), "state":dir.path()
        });
        let mut command = crate::test_python::command();
        let path = command
            .get_envs()
            .find_map(|(name, value)| (name == "PATH").then_some(value).flatten())
            .unwrap();
        let path = std::env::join_paths(
            std::iter::once(dir.path().to_owned()).chain(std::env::split_paths(path)),
        )
        .unwrap();
        command
            .args(["-m", "plangraph.spawner.cli", "--state"])
            .arg(dir.path())
            .arg("launch-spec")
            .env("PLANGRAPH_BUILD_MOUNTS", dir.path())
            .env("PATH", path)
            .env_remove("PG_JAIL_BIN")
            .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        super::super::export_review_pin(&mut command, &pin)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            marker.is_file(),
            "the admission command did not run: {stderr}"
        );
        assert!(
            output.status.success() || output.status.code() == Some(2),
            "{stderr}"
        );
        assert!(!stderr.contains("launch-spec failed"), "{stderr}");
    }

    /// An escaped descendant can keep its pipe ends, but the adapter must release ours.
    #[test]
    fn launch_adapter_closes_pipes_held_by_an_escaped_child() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("escaped");
        let adapter = script(
            dir.path(),
            &format!(
                "setsid sh -c 'echo \"$$\" > \"$1\"; exec sleep 30' sh '{}' &\nsleep 0.2",
                pid_file.display()
            ),
        );
        let result = adapter.request(dir.path(), &json!({}), Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let targets: Vec<_> = [1, 2]
            .map(|fd| std::fs::read_link(format!("/proc/{pid}/fd/{fd}")).unwrap())
            .into();
        let open = std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|pipe| targets.contains(&pipe)));
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(result.is_err());
        assert!(!open, "launch adapter kept the escaped process pipes open");
    }
}
