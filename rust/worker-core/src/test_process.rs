//! A deadline and an owned process scope for each affected-test command.
use crate::run::group::{
    stop_group, Confinement, Grouped, LaunchSpec, Launcher, RunLimits, StopOutcome, SystemLauncher,
};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    process::{Command, ExitStatus, Output},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "linux")]
static SUBREAPER: AtomicBool = AtomicBool::new(false);
const CLEANUP: Duration = Duration::from_secs(5);

#[cfg(unix)]
extern "C" fn interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

/// Let the test runner stop its command scope on interruption.
pub fn install_signal_handlers() -> io::Result<()> {
    #[cfg(unix)]
    // SAFETY: the handler only assigns an atomic flag.
    unsafe {
        let mut action = std::mem::zeroed::<libc::sigaction>();
        action.sa_sigaction = interrupt as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        for signal in [libc::SIGINT, libc::SIGTERM] {
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: this changes adoption only for descendants of this runner.
        if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        SUBREAPER.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// Select live output or bounded capture for a test command.
#[derive(Clone, Copy)]
pub enum Streams {
    Live,
    Capture,
}

/// A test command whose scope is stopped on drop.
pub struct Child {
    owned: Grouped,
    output: mpsc::Receiver<(bool, io::Result<Vec<u8>>)>,
    stopped: bool,
}

fn drain(
    mut source: impl Read + Send + 'static,
    stderr: bool,
    mode: Streams,
    output: mpsc::Sender<(bool, io::Result<Vec<u8>>)>,
) -> io::Result<()> {
    thread::Builder::new().spawn(move || {
        let mut captured = Vec::new();
        let result = match (mode, stderr) {
            (Streams::Live, true) => io::copy(&mut source, &mut io::stderr()).map(|_| ()),
            (Streams::Live, false) => {
                let mut stdout = io::stdout();
                io::copy(&mut source, &mut stdout).and_then(|_| stdout.flush())
            }
            (Streams::Capture, _) => (&mut source)
                .take(8 * 1024 * 1024)
                .read_to_end(&mut captured)
                .and_then(|_| io::copy(&mut source, &mut io::sink()).map(|_| ())),
        };
        let _ = output.send((stderr, result.map(|_| captured)));
    })?;
    Ok(())
}

/// Start a test command with owned descendants and drained output.
pub fn start(command: &Command, mode: Streams) -> io::Result<Child> {
    let cwd = command
        .get_current_dir()
        .map(std::path::absolute)
        .unwrap_or_else(std::env::current_dir)?;
    let args: Vec<_> = command.get_args().map(ToOwned::to_owned).collect();
    let mut env: BTreeMap<_, _> = std::env::vars_os().collect();
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => env.insert(key.to_owned(), value.to_owned()),
            None => env.remove(key),
        };
    }
    let env: Vec<_> = env.into_iter().collect();
    let confinement = Confinement::Plain;
    #[cfg(target_os = "linux")]
    let confinement =
        if !cfg!(test) && crate::run::group_unix::scope_available(crate::run::group::RUNS_SLICE) {
            Confinement::default()
        } else {
            confinement
        };
    let unit = format!("pg-test-{}", crate::run::record::new_run_id());
    let owned = SystemLauncher
        .launch(
            &unit,
            &LaunchSpec {
                program: command.get_program(),
                args: &args,
                cwd: &cwd,
                env: &env,
                stdin_piped: false,
            },
            &confinement,
            &RunLimits::default(),
        )
        .map_err(io::Error::other)?;
    let (tx, output) = mpsc::channel();
    let mut child = Child {
        owned,
        output,
        stopped: false,
    };
    drain(
        child.owned.child.stdout.take().expect("piped stdout"),
        false,
        mode,
        tx.clone(),
    )?;
    drain(
        child.owned.child.stderr.take().expect("piped stderr"),
        true,
        mode,
        tx,
    )?;
    Ok(child)
}

impl Child {
    /// Observe leader exit while retaining its identity for cleanup.
    pub fn exited(&mut self) -> io::Result<bool> {
        #[cfg(target_os = "linux")]
        return match crate::run::group_unix::leader_exited(&self.owned.child) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.owned.child.try_wait().map(|status| status.is_some())
            }
            observed => observed,
        };
        #[cfg(not(target_os = "linux"))]
        return self.owned.child.try_wait().map(|status| status.is_some());
    }

    /// Stop the owned scope and wait for its live members before reaping the leader.
    pub fn stop(&mut self) -> io::Result<ExitStatus> {
        if self.stopped {
            return self.owned.child.wait();
        }
        let group = self.owned.group.as_ref();
        // A /proc scan can miss a descendant born while it runs. Signal the
        // group while the unreaped leader still reserves its process group ID.
        #[cfg(target_os = "linux")]
        group.kill();
        if let StopOutcome::Survivors(pids) = stop_group(group, Duration::ZERO, CLEANUP) {
            return Err(io::Error::other(format!(
                "test scope still active: {pids:?}"
            )));
        }
        self.stopped = true;
        self.owned.child.wait()
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = self.stop();
        }
    }
}

/// Check whether the process has received a cancellation signal.
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

/// Report cancellation or expiration of the enclosing test deadline.
pub fn checkpoint(deadline: Instant) -> io::Result<()> {
    if interrupted() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "affected tests interrupted",
        ))
    } else if Instant::now() >= deadline {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "affected test wall-clock budget expired",
        ))
    } else {
        Ok(())
    }
}

/// Run and reap a test command within the enclosing deadline.
pub fn execute(command: &Command, deadline: Instant, mode: Streams) -> io::Result<Output> {
    checkpoint(deadline)?;
    #[cfg(target_os = "linux")]
    let existing = children()?;
    let mut child = start(command, mode)?;
    let observed = loop {
        if let Err(error) = checkpoint(deadline) {
            break Err(error);
        }
        if child.exited()? {
            break Ok(());
        }
        thread::sleep(
            Duration::from_millis(15).min(deadline.saturating_duration_since(Instant::now())),
        );
    };
    let status = child.stop()?;
    #[cfg(target_os = "linux")]
    reap_adopted(&existing)?;
    let mut result = Output {
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    let drain_by = Instant::now() + Duration::from_millis(500);
    for _ in 0..2 {
        let (stderr, bytes) = child
            .output
            .recv_timeout(drain_by.saturating_duration_since(Instant::now()))
            .map_err(|_| io::Error::other("test scope left an open output pipe"))?;
        *if stderr {
            &mut result.stderr
        } else {
            &mut result.stdout
        } = bytes?;
    }
    observed?;
    Ok(result)
}

#[cfg(target_os = "linux")]
fn children() -> io::Result<std::collections::BTreeSet<i32>> {
    use std::fs;
    let mut children = std::collections::BTreeSet::new();
    if !SUBREAPER.load(Ordering::Relaxed) {
        return Ok(children);
    }
    for thread in fs::read_dir("/proc/self/task")? {
        let thread = thread?;
        match fs::read_to_string(thread.path().join("children")) {
            Ok(list) => children.extend(
                list.split_ascii_whitespace()
                    .filter_map(|word| word.parse::<i32>().ok()),
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(children)
}

#[cfg(target_os = "linux")]
fn reap_adopted(existing: &std::collections::BTreeSet<i32>) -> io::Result<()> {
    let deadline = Instant::now() + CLEANUP;
    loop {
        let current = children()?;
        if current.is_subset(existing) {
            return Ok(());
        }
        for &pid in current.difference(existing) {
            // SAFETY: these children were adopted by this single-command subreaper,
            // and remain our children (including zombies) until waitpid consumes them.
            unsafe {
                if libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) == 0 {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("adopted test children did not exit"));
        }
        thread::sleep(Duration::from_millis(15));
    }
}

/// Reap any adopted children after the runner's final test command.
pub fn cleanup() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    reap_adopted(&std::collections::BTreeSet::new())?;
    Ok(())
}

/// Check that a prepared test tool is an executable file.
pub fn executable(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|data| data.is_file() && data.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::run::group::{Identity, RunGroup};
    use std::sync::{atomic::AtomicUsize, Arc};

    struct ForkingGroup {
        identity: Identity,
        killed: AtomicBool,
        scans_after_kill: Arc<AtomicUsize>,
    }

    impl RunGroup for ForkingGroup {
        /// Return the ownership identity used for teardown.
        fn identity(&self) -> &Identity {
            &self.identity
        }

        /// A scan can miss the child before the kill, and can see it until it exits.
        fn members(&self) -> io::Result<Vec<u32>> {
            let exiting = self.killed.load(Ordering::Relaxed)
                && self.scans_after_kill.fetch_add(1, Ordering::Relaxed) == 0;
            Ok(if exiting {
                vec![self.identity.pid]
            } else {
                vec![]
            })
        }

        /// Immediate cleanup skips graceful termination.
        fn terminate(&self) {
            panic!("affected commands must stop without a grace period");
        }

        /// Start the descendant's simulated exit.
        fn kill(&self) {
            self.killed.store(true, Ordering::Relaxed);
        }
    }

    /// Wait for the group even if an inventory before signaling would miss a descendant.
    #[test]
    fn affected_stop_kills_before_confirming_group_is_empty() {
        let mut child = start(&Command::new("true"), Streams::Capture).unwrap();
        let scans_after_kill = Arc::new(AtomicUsize::new(0));
        child.owned.group = Box::new(ForkingGroup {
            identity: Identity {
                pid: child.owned.child.id(),
                start_time: None,
                group: None,
            },
            killed: AtomicBool::new(false),
            scans_after_kill: Arc::clone(&scans_after_kill),
        });

        assert!(child.stop().unwrap().success());
        assert!(
            scans_after_kill.load(Ordering::Relaxed) >= 2,
            "cleanup must observe the group empty after signaling it"
        );
    }
}
