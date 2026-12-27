//! Exercise shared artifacts and admission through the local host-run transport.
use super::{git, World};
use plangraph_cli::site::host_run::sh_quote;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, ExitStatus},
    thread,
    time::{Duration, Instant},
};

const BUILD: &str = r#"mkdir -p "$CARGO_TARGET_DIR" &&
{ printf '#!/bin/sh\necho artifact-'; cat a.txt; } > "$CARGO_TARGET_DIR/program" &&
chmod +x "$CARGO_TARGET_DIR/program""#;
const TEST: &str = r#""$CARGO_TARGET_DIR/program""#;

struct Run {
    client: Child,
    log: PathBuf,
}

impl Run {
    /// Start the real CLI and keep its live output available during the wait.
    fn start(world: &World, label: &str, checkout: &Path, wait: &str, commands: &[&str]) -> Self {
        let log = world.dir.path().join(format!("{label}.log"));
        let output = File::create(&log).unwrap();
        let client = world
            .command(&[checkout.to_str().unwrap()])
            .args(commands)
            .env("PLANGRAPH_HOST_RUN_TARGET_WAIT_SECS", wait)
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .spawn()
            .unwrap();
        Self { client, log }
    }

    /// Return everything emitted so far by the controller and destination.
    fn output(&self) -> String {
        fs::read_to_string(&self.log).unwrap()
    }

    /// Await a marker or output line and include the transcript if it never comes.
    fn expect(&mut self, condition: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let output = self.output();
            if condition(&output) {
                return;
            }
            assert!(
                self.client.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "condition missing from run output:\n{}",
                self.output()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Reap the client within the fixture budget.
    fn finish(&mut self) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = self.client.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "{}", self.output());
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.client.kill();
        let _ = self.client.wait();
    }
}

/// Hold the base run in its test after installing its program, then check the shared binary.
fn base_run(world: &World) -> (Run, PathBuf, String, libc::pid_t) {
    let root = world.dir.path();
    let ready = root.join("testing-base");
    let release = root.join("release-base");
    let base = root.join("remote-main");
    let head = git(&base, &["rev-parse", "HEAD"]);
    let command = format!(
        "printf '%s\\n' \"$$\" > {}; while [ ! -e {} ]; do sleep 0.05; done; {TEST}",
        sh_quote(ready.to_str().unwrap()),
        sh_quote(release.to_str().unwrap())
    );
    let mut first = Run::start(world, "first", &base, "15", &[BUILD, &command]);
    let step_pid = || fs::read_to_string(&ready).ok()?.trim().parse().ok();
    first.expect(|_| step_pid().is_some());
    (first, release, head, step_pid().unwrap())
}

/// Give the competing run a different program at its own commit.
fn commit_next(world: &World) -> PathBuf {
    let checkout = world.local();
    fs::write(checkout.join("a.txt"), "next\n").unwrap();
    git(&checkout, &["commit", "-q", "-am", "next"]);
    checkout
}

/// Wait for the real holder identity to appear before allowing either command list to advance.
fn expect_holder(second: &mut Run, head: &str) -> libc::pid_t {
    let prefix = format!("host-run waits for a Cargo lease: host-run commit={head} started=");
    second.expect(|output| output.lines().any(|line| line.starts_with(&prefix)));
    second
        .output()
        .lines()
        .find_map(|line| line.strip_prefix(&prefix)?.rsplit_once(" pid="))
        .unwrap()
        .1
        .parse()
        .unwrap()
}

/// A competing commit cannot overwrite the program before the first commit finishes using it.
#[test]
fn host_run_target_hold_keeps_each_commit_on_its_own_program() {
    let world = World::new();
    let next = commit_next(&world);
    let (mut first, release, head, _) = base_run(&world);
    let mut second = Run::start(&world, "second", &next, "15", &[BUILD, TEST]);
    expect_holder(&mut second, &head);
    fs::write(release, "").unwrap();
    assert!(first.finish().success(), "{}", first.output());
    assert!(second.finish().success(), "{}", second.output());
    assert!(first.output().lines().any(|line| line == "artifact-base"));
    assert!(second.output().lines().any(|line| line == "artifact-next"));
}

/// A dead destination holder's step is cancelled and a waiting run proceeds without a file removal.
#[test]
fn host_run_target_hold_releases_when_the_destination_holder_is_killed() {
    let world = World::new();
    let next = commit_next(&world);
    let (mut first, _, head, step) = base_run(&world);
    let mut second = Run::start(&world, "second", &next, "15", &[BUILD, TEST]);
    let holder = expect_holder(&mut second, &head);
    // SAFETY: the waiting run identified the fixture's live holder of its isolated target.
    assert_eq!(unsafe { libc::kill(holder, libc::SIGKILL) }, 0);
    assert_eq!(first.finish().code(), Some(137), "{}", first.output());
    assert!(second.finish().success(), "{}", second.output());
    assert!(second.output().lines().any(|line| line == "artifact-next"));
    // SAFETY: signal zero probes the isolated fixture child without affecting it.
    assert_eq!(unsafe { libc::kill(step, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

/// A timed-out run refuses before its first command can touch the shared target.
#[test]
fn host_run_target_hold_timeout_runs_no_commands() {
    let world = World::new();
    let (_first, _, head, _) = base_run(&world);
    let next = commit_next(&world);
    let marker = world.dir.path().join("should-not-run");
    let command = format!("touch {}", sh_quote(marker.to_str().unwrap()));
    let mut second = Run::start(&world, "second", &next, "1", &[&command]);
    let status = second.finish();
    let output = second.output();
    assert_eq!(status.code(), Some(2), "{output}");
    assert!(
        output.contains("cargo_lease_timeout: cargo lease unavailable"),
        "{output}"
    );
    assert!(output.contains(&head), "{output}");
    assert!(!marker.exists(), "{output}");
}
