#![cfg(target_os = "linux")]

use pg_worker_core::disk_pressure::{self, Limits};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::MetadataExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Build(Child);

impl Drop for Build {
    /// Terminate and reap the stand-in even when an assertion leaves it stopped.
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Build {
    /// Read the kernel's current stop state for the fixture.
    fn stopped(&self) -> bool {
        let status = fs::read_to_string(format!("/proc/{}/status", self.0.id())).unwrap();
        status.lines().any(|line| line.starts_with("State:\tT"))
    }

    /// Allow scheduling time for a real stop or continue to reach the fixture.
    fn wait_for_stop_state(&self, stopped: bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while self.stopped() != stopped && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(self.stopped(), stopped);
    }
}

/// Drive the real pause controller with deterministic device samples and disposable builds.
#[test]
fn held_device_pauses_youngest_cargo_and_resumes_it() {
    if std::env::var_os("PG_FIXTURE_BUILD").is_some() {
        println!("fixture ready");
        std::io::stdout().flush().unwrap();
        let _ = std::io::stdin().read(&mut [0u8]);
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let cargo = root.join("cargo");
    pg_worker_core::executable_test_support::write_executable(
        &cargo,
        fs::read(std::env::current_exe().unwrap()).unwrap(),
    );
    let spawn = || {
        let mut build = Build(
            pg_worker_core::executable_test_support::spawn(
                Command::new(&cargo)
                    .args([
                        "--exact",
                        "held_device_pauses_youngest_cargo_and_resumes_it",
                        "--nocapture",
                    ])
                    .env("PG_FIXTURE_BUILD", "1")
                    .env("CARGO_TARGET_DIR", root)
                    .env_remove("CARGO_BUILD_TARGET_DIR")
                    .current_dir(root)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped()),
            )
            .unwrap(),
        );
        assert!(BufReader::new(build.0.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .any(|line| line == "fixture ready"));
        build
    };
    let older = spawn();
    std::thread::sleep(Duration::from_millis(30));
    let younger = spawn();

    let state = root.join("state");
    let roots = [root.canonicalize().unwrap()];
    let device = root.metadata().unwrap().dev();
    let limits = Limits::new(1, 2, 3).unwrap();
    let tick = |at, free| {
        let sample =
            disk_pressure::record(&state, at, BTreeMap::from([(device, free)]), limits).unwrap();
        disk_pressure::control_builds(&state, &roots, true).unwrap();
        sample.cleanup_needed()
    };
    assert!(tick(100, 2));
    younger.wait_for_stop_state(true);
    assert!(!older.stopped());

    // SAFETY: this PID is the live child owned and reaped by the fixture.
    assert_eq!(
        unsafe { libc::kill(younger.0.id() as libc::pid_t, libc::SIGCONT) },
        0
    );
    younger.wait_for_stop_state(false);
    assert!(tick(120, 2));
    younger.wait_for_stop_state(true);

    let journal = state.join("disk-paused-builds.json");
    let saved = fs::read(&journal).unwrap();
    fs::write(&journal, "{").unwrap();
    disk_pressure::control_builds(&state, &roots, false).unwrap();
    assert_eq!(fs::read(&journal).unwrap(), b"{");
    assert!(younger.stopped());
    fs::write(&journal, saved).unwrap();
    disk_pressure::control_builds(&state, &roots, false).unwrap();
    younger.wait_for_stop_state(false);
    older.wait_for_stop_state(false);

    assert!(tick(140, 2));
    younger.wait_for_stop_state(true);
    assert!(!tick(160, 3));
    younger.wait_for_stop_state(false);
    older.wait_for_stop_state(false);
}
