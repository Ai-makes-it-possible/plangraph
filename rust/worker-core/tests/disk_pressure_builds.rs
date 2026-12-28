#![cfg(target_os = "linux")]

#[path = "support/disk_hygiene.rs"]
#[allow(dead_code)] // The sampler fixture needs no Git checkout.
mod support;

use pg_worker_core::{
    disk_pressure::{self, Limits},
    disk_pressure_tick as pressure,
    disk_runtime::disk_space,
    executable_test_support, host_command,
};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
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

fn cargo_fixture(root: &Path) -> PathBuf {
    let cargo = root.join("cargo");
    executable_test_support::write_executable(
        &cargo,
        fs::read(std::env::current_exe().unwrap()).unwrap(),
    );
    cargo
}

fn spawn_build(cargo: &Path, root: &Path) -> Build {
    let mut build = Build(
        executable_test_support::spawn(
            Command::new(cargo)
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
    let cargo = cargo_fixture(root);
    let older = spawn_build(&cargo, root);
    std::thread::sleep(Duration::from_millis(30));
    let younger = spawn_build(&cargo, root);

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

/// Observe pressure, cleanup requests and build control with healthy and invalid site settings.
#[test]
fn sample_pressure_cli_requests_cleanup_and_controls_a_fixture_build() {
    const RESUME: &str = "PG_TEST_PRESSURE_RESUME";
    if std::env::var_os(RESUME).is_some() {
        let state = pg_worker_core::cleanup_policy::site_state().unwrap();
        let error = pressure::tick_with_limits(&state, Limits::new(1, 2, 3).unwrap()).unwrap_err();
        assert!(error
            .to_string()
            .contains("hand-writer settings unavailable"));
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let checkout = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let checkout_device = checkout.path().metadata().unwrap().dev();
    let root_device = fs::metadata("/").unwrap().dev();
    let writer_device =
        if checkout_device == root.metadata().unwrap().dev() || checkout_device == root_device {
            tempfile::tempdir_in("/dev/shm").unwrap()
        } else {
            checkout
        };
    let writers = writer_device.path().canonicalize().unwrap();
    let device = writers.metadata().unwrap().dev();
    assert_ne!(device, root.metadata().unwrap().dev());
    assert_ne!(device, root_device);
    let build = spawn_build(&cargo_fixture(&root), &writers);
    let state = root.join("state");
    let cleanup = root.join("cleanup");
    executable_test_support::write_script(
        &root,
        "systemctl",
        "#!/bin/sh\n[ \"$*\" = '--user start --no-block pg-disk-hygiene.service' ] || exit 1\nprintf 'cleanup\\n' >> \"$PG_TEST_CLEANUP\"\n",
    );
    // A line above both filesystems' capacity forces a hold regardless of free-space changes.
    let hold = [Path::new("/"), root.as_path(), writers.as_path()]
        .map(|path| disk_space(path).unwrap().total >> 30)
        .into_iter()
        .max()
        .unwrap()
        .max(1)
        + 1;
    let sampler = |mut command: Command| {
        command.env_clear();
        support::fixture_environment(&mut command, &root);
        command
            .env("PATH", &root)
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("PLANGRAPH_HAND_WRITER_ROOTS", &writers)
            .env("PG_TEST_CLEANUP", &cleanup);
        command
    };
    let sample = |pause: Option<&str>, hold: u64| {
        let mut command = sampler(Command::new(env!("CARGO_BIN_EXE_pg-disk-hygiene")));
        command
            .env("PG_DISK_FLOOR_GIB", "1")
            .env("PG_DISK_HOLD_GIB", hold.to_string())
            .env("PG_DISK_RESUME_GIB", (hold + 1).to_string())
            .arg("--sample-pressure");
        if let Some(value) = pause {
            command.env("PG_DISK_PAUSE_BUILDS", value);
        }
        host_command::capture(&mut command, Duration::from_secs(15)).unwrap()
    };
    let tick = |pause| {
        let output = sample(pause, hold);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("cleanup_needed=true"));
    };
    tick(Some("0"));
    assert!(!build.stopped());
    assert!(!state.join("disk-paused-builds.json").exists());
    tick(Some("1"));
    build.wait_for_stop_state(true);
    tick(None);
    build.wait_for_stop_state(false);

    let snapshot_file = state.join("disk-build-pressure.json");
    fs::remove_file(&snapshot_file).unwrap();
    let absent = u64::MAX;
    let hold_bytes = hold << 30;
    let resume_bytes = (hold + 1) << 30;
    disk_pressure::record(
        &state,
        1,
        BTreeMap::from([(absent, hold_bytes)]),
        Limits::new(1 << 30, hold_bytes, resume_bytes).unwrap(),
    )
    .unwrap();
    let config = root.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("hand-writer-reaper.env"), b"\xff").unwrap();

    let failed_sample = |hold| {
        let output = sample(Some("1"), hold);
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("hand-writer settings unavailable")
        );
        serde_json::from_slice::<serde_json::Value>(&fs::read(&snapshot_file).unwrap()).unwrap()
    };
    let snapshot = failed_sample(hold);
    let known = &snapshot["devices"][device.to_string()];
    assert!(known["free"].as_u64().unwrap() < hold_bytes, "{known}");
    assert_eq!(known["held_since"], known["at"]);
    assert_eq!(snapshot["devices"][absent.to_string()]["held_since"], 1);
    build.wait_for_stop_state(true);
    assert_eq!(fs::read_to_string(&cleanup).unwrap(), "cleanup\n".repeat(4));

    // Exercise the same sampler with byte limits so a small tmpfs can reach the resume line.
    let mut resume = sampler(Command::new(std::env::current_exe().unwrap()));
    resume
        .args([
            "--exact",
            "sample_pressure_cli_requests_cleanup_and_controls_a_fixture_build",
        ])
        .env(RESUME, "1")
        .env("PG_DISK_PAUSE_BUILDS", "1");
    let output = host_command::capture(&mut resume, Duration::from_secs(15)).unwrap();
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
        "{output:?}"
    );
    let sample: serde_json::Value =
        serde_json::from_slice(&fs::read(&snapshot_file).unwrap()).unwrap();
    let known = &sample["devices"][device.to_string()];
    assert!(known["free"].as_u64().unwrap() > 3, "{known}");
    assert!(known["held_since"].is_null(), "{known}");
    assert_eq!(sample["devices"][absent.to_string()]["held_since"], 1);
    build.wait_for_stop_state(false);
}

/// The integration harness runs the fixture without registering the sampler's unit tests.
#[test]
fn integration_harness_keeps_sampler_units_in_the_library() {
    let listing = Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .output()
        .unwrap();
    assert!(listing.status.success());
    let listing = String::from_utf8(listing.stdout).unwrap();
    assert!(listing.contains("sample_pressure_cli_requests_cleanup_and_controls_a_fixture_build"));
    let sampler_tests = [
        "samples_a_mount_without_a_worktree_container",
        "mountpoint_sample_rejects_a_symlink",
        "changed_build_mount_preserves_the_hold_and_requests_cleanup",
        "hand_writer_pressure_records_stopped_builds",
    ];
    for test in listing
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
    {
        let name = test.rsplit("::").next().unwrap();
        assert!(
            !sampler_tests.contains(&name),
            "duplicated sampler test: {test}"
        );
    }
}
