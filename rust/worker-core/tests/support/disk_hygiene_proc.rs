//! Live Linux process fixtures for disk-hygiene tests.
use std::{fs, path::Path, process::Command, time::Duration};

/// Reap the fixture within a fixed budget, including after a panic in the test.
struct FixtureChild(std::process::Child);

impl FixtureChild {
    /// Check exit without blocking on the child.
    fn finish(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.0.try_wait()? {
                return Ok(status);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "fixture cargo child did not exit",
                ));
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }
}

impl Drop for FixtureChild {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.0.kill();
            let _ = self.finish();
        }
    }
}

/// Kernel paths for the one child this fixture started and keeps alive.
#[allow(dead_code)]
pub struct LiveCargo {
    proc: std::path::PathBuf,
    descriptor: i32,
}

#[allow(dead_code)]
impl LiveCargo {
    /// Read the live child's actual working directory.
    pub fn cwd(&self) -> std::io::Result<std::path::PathBuf> {
        fs::read_link(self.proc.join("cwd"))
    }

    /// Read the actual file held open by the child.
    pub fn open_file(&self) -> std::io::Result<std::path::PathBuf> {
        fs::read_link(self.proc.join("fd").join(self.descriptor.to_string()))
    }
}

/// Wait for the child's atomic descriptor message on its private readiness pipe.
fn cargo_descriptor(stdout: &mut std::process::ChildStdout) -> std::io::Result<i32> {
    use std::{
        io::{self, Read},
        os::fd::AsRawFd,
    };

    let mut fd = libc::pollfd {
        fd: stdout.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd points to the one valid pipe descriptor throughout this call.
    match unsafe { libc::poll(&mut fd, 1, 10_000) } {
        -1 => return Err(io::Error::last_os_error()),
        0 => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "fixture cargo child did not become ready",
            ))
        }
        _ => {}
    }
    let mut bytes = [0; std::mem::size_of::<i32>()];
    // The child writes one pipe-atomic message. Refuse a short read instead of waiting again.
    if stdout.read(&mut bytes)? != bytes.len() {
        return Err(io::Error::other("incomplete fixture descriptor message"));
    }
    Ok(i32::from_ne_bytes(bytes))
}

/// Hold a non-dumpable process in the real proc table while the CLI reads it.
#[allow(dead_code)]
pub fn with_unreadable_proc<T>(binary: &str, path: &Path, run: impl FnOnce(u32) -> T) -> T {
    let mut command = Command::new(binary);
    command
        .arg("unreadable-cargo")
        .arg(path)
        .current_dir(path.parent().unwrap());
    with_unreadable_proc_command(command, run)
}

/// Verify the real proc permission failure before running the reclamation fixture.
#[allow(dead_code)]
pub fn with_unreadable_proc_command<T>(mut command: Command, run: impl FnOnce(u32) -> T) -> T {
    use std::process::Stdio;

    let mut child = FixtureChild(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    cargo_descriptor(child.0.stdout.as_mut().unwrap()).unwrap();
    let pid = child.0.id();
    assert_eq!(
        fs::read_link(format!("/proc/{pid}/cwd"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    let result = run(pid);
    drop(child.0.stdin.take());
    assert!(child.finish().unwrap().success());
    result
}

/// Start a named Cargo leader and give the sweep access to its observed kernel evidence.
#[allow(dead_code)]
pub fn with_live_cargo<T>(
    binary: &str,
    cwd: &Path,
    file: &Path,
    sweep: impl FnOnce(&LiveCargo) -> T,
) -> T {
    use std::process::Stdio;

    let stderr = tempfile::NamedTempFile::new().unwrap();
    let diagnostics = || fs::read_to_string(stderr.path()).unwrap_or_default();
    let mut child = FixtureChild(
        Command::new(binary)
            .arg("cargo")
            .arg(file)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr.as_file().try_clone().unwrap())
            .spawn()
            .unwrap(),
    );
    let descriptor = cargo_descriptor(child.0.stdout.as_mut().unwrap())
        .unwrap_or_else(|error| panic!("{error}: {}", diagnostics()));
    let proc = std::path::PathBuf::from(format!("/proc/{}", child.0.id()));
    assert_eq!(
        fs::read_to_string(proc.join("comm")).unwrap().trim_end(),
        "cargo"
    );
    let live = LiveCargo { proc, descriptor };
    assert_eq!(live.cwd().unwrap(), cwd.canonicalize().unwrap());
    assert_eq!(live.open_file().unwrap(), file.canonicalize().unwrap());
    let result = sweep(&live);
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "fixture cargo child exited during sweep: {}",
        diagnostics()
    );
    drop(child.0.stdin.take());
    let status = child
        .finish()
        .unwrap_or_else(|error| panic!("{error}: {}", diagnostics()));
    assert!(
        status.success(),
        "fixture cargo child exited with {status}: {}",
        diagnostics()
    );
    result
}
