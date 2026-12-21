#![cfg(target_os = "linux")]

use pg_worker_core::disk_runtime;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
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
}

/// Exercise the deployed tick without starting a real cleanup or pausing another process.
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

    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    pg_worker_core::executable_test_support::write_script(&bin, "systemctl", "#!/bin/sh\nexit 0\n");
    let output = |hold: u64, resume: u64, pause: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_pg-disk-hygiene"))
            .arg("--sample-pressure")
            .env("PATH", &bin)
            .env("PLANGRAPH_SPAWN_STATE", root.join("state"))
            .env("PLANGRAPH_HAND_WRITER_ROOTS", root)
            .env("PG_DISK_PAUSE_BUILDS", if pause { "1" } else { "0" })
            .env("PG_DISK_FLOOR_GIB", "1")
            .env("PG_DISK_HOLD_GIB", hold.to_string())
            .env("PG_DISK_RESUME_GIB", resume.to_string())
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PLANGRAPH_WORKTREE_MOUNTS")
            .env("HOME", root)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    let free = disk_runtime::disk_space(root).unwrap().free >> 30;
    let tick = output(free + 2, free + 3, true);
    assert!(tick.contains("cleanup_needed=true"));
    let end = Instant::now() + Duration::from_secs(1);
    while !younger.stopped() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(younger.stopped(), "{tick}");
    assert!(!older.stopped(), "{tick}");

    let recovered = output(2, 3, free >= 3);
    if free >= 3 {
        assert!(recovered.contains("cleanup_needed=false"), "{recovered}");
    }
    let end = Instant::now() + Duration::from_secs(1);
    while younger.stopped() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!younger.stopped());
}
