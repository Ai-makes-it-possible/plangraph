//! Shared process ownership for affected-test commands.
pub(super) use pg_worker_core::test_process::{
    cleanup, executable, execute, install_signal_handlers, Streams,
};

#[cfg(all(test, target_os = "linux"))]
use std::{
    io,
    process::{Command, ExitStatus},
    time::{Duration, Instant},
};

#[cfg(all(test, target_os = "linux"))]
fn run(command: &Command, budget: Duration) -> io::Result<ExitStatus> {
    execute(command, Instant::now() + budget, Streams::Capture).map(|output| output.status)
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
        let running = || {
            fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|stat| parse_stat(&stat))
                .is_some_and(|(state, _, _)| !matches!(state, 'X' | 'Z'))
        };
        // A dying process leaves the member list of its scope before /proc shows it as a zombie.
        let gone_by = Instant::now() + Duration::from_secs(2);
        while running() && Instant::now() < gone_by {
            std::thread::sleep(Duration::from_millis(10));
        }
        let live = running();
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
