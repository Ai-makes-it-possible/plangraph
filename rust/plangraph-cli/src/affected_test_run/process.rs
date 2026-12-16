//! A deadline and an owned process scope for each affected-test command.
use pg_worker_core::run::group::{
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

pub(super) fn install_signal_handlers() -> io::Result<()> {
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

#[derive(Clone, Copy)]
pub(super) enum Streams {
    Live,
    Capture,
}

pub(super) struct Child {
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

pub(super) fn start(command: &Command, mode: Streams) -> io::Result<Child> {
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
    let confinement = if !cfg!(test)
        && pg_worker_core::run::group_unix::scope_available(pg_worker_core::run::group::RUNS_SLICE)
    {
        Confinement::default()
    } else {
        confinement
    };
    let unit = format!("pg-test-{}", pg_worker_core::run::record::new_run_id());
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
    pub(super) fn exited(&mut self) -> io::Result<bool> {
        #[cfg(target_os = "linux")]
        return match pg_worker_core::run::group_unix::leader_exited(&self.owned.child) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.owned.child.try_wait().map(|status| status.is_some())
            }
            observed => observed,
        };
        #[cfg(not(target_os = "linux"))]
        return self.owned.child.try_wait().map(|status| status.is_some());
    }

    pub(super) fn stop(&mut self) -> io::Result<ExitStatus> {
        if let StopOutcome::Survivors(pids) =
            stop_group(self.owned.group.as_ref(), Duration::ZERO, CLEANUP)
        {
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

pub(super) fn checkpoint(deadline: Instant) -> io::Result<()> {
    if INTERRUPTED.load(Ordering::Relaxed) {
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

pub(super) fn execute(command: &Command, deadline: Instant, mode: Streams) -> io::Result<Output> {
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

#[cfg(all(test, target_os = "linux"))]
fn run(command: &Command, budget: Duration) -> io::Result<ExitStatus> {
    execute(command, Instant::now() + budget, Streams::Capture).map(|output| output.status)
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

pub(super) fn cleanup() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    reap_adopted(&std::collections::BTreeSet::new())?;
    Ok(())
}
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use pg_worker_core::run::group_unix::parse_stat;
    use std::fs;

    #[test]
    fn affected_step_reaps_background_tests_after_normal_exit() {
        let dir = tempfile::tempdir().unwrap();
        let status = run(
            Command::new("sh").current_dir(dir.path()).args([
                "-c",
                "sleep 60 </dev/null >/dev/null 2>&1 & echo $! > child",
            ]),
            Duration::from_secs(2),
        )
        .unwrap();
        let pid: u32 = fs::read_to_string(dir.path().join("child"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let live = fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| parse_stat(&stat))
            .is_some_and(|(state, _, _)| !matches!(state, 'X' | 'Z'));
        if live {
            // SAFETY: this PID belongs to the sleep spawned by this fixture.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
        assert!(status.success());
        assert!(!live, "a background test survived the affected step");
    }

    #[test]
    fn affected_step_enforces_the_remaining_wall_clock_budget() {
        let result = run(Command::new("sleep").arg("0.3"), Duration::from_millis(30));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
}
