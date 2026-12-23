#![cfg(target_os = "linux")]

use std::{
    fs,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    process::Command,
};

/// Run the service command with its own configuration and an explicit enrollment.
fn service(state: &Path, root: Option<&Path>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-disk-hygiene"));
    command
        .arg("--reap-ended-processes")
        .env("HOME", state)
        .env("XDG_CONFIG_HOME", state)
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env("HOST_LINK_ID", "fixture")
        .env("PG_ENDED_RUN_PROCESS_MIN_AGE_SECS", "3600")
        .env_remove("PG_ENDED_RUN_PROCESS_APPLY")
        .env_remove("PG_ENDED_RUN_PROCESS_ORPHANS")
        .env_remove("PG_ENDED_RUN_PROCESS_ROOTS");
    if let Some(root) = root {
        command.env("PG_ENDED_RUN_PROCESS_ROOTS", root);
    }
    command
}

/// A malformed byte sequence is distinct from an absent age setting.
#[test]
fn service_entry_reports_non_unicode_age_as_invalid() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let temp = tempfile::tempdir().unwrap();
    let output = service(temp.path(), None)
        .env(
            "PG_ENDED_RUN_PROCESS_MIN_AGE_SECS",
            OsString::from_vec(vec![0xff]),
        )
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    let journal = String::from_utf8(output.stdout).unwrap();
    assert!(
        journal.contains("invalid PG_ENDED_RUN_PROCESS_MIN_AGE_SECS"),
        "{journal}"
    );
}

/// The shipped service uses a separate report-first gate for process cleanup.
#[test]
fn service_entry_uses_independent_apply_gate() {
    let unit = include_str!("../../../deploy/systemd/pg-disk-hygiene.service");
    let pre = unit
        .find(" --reap-ended-processes")
        .expect("process pre-start");
    assert!(pre < unit.find("ExecStart=").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap();
    let roots = state.join("writers");
    fs::create_dir(&roots).unwrap();

    for gate in [None, Some("0"), Some("1"), Some("invalid")] {
        let mut command = service(&state, Some(&roots));
        if let Some(value) = gate {
            command.env("PG_ENDED_RUN_PROCESS_APPLY", value);
        }
        let output = command.output().unwrap();
        assert_eq!(
            output.status.success(),
            gate != Some("invalid"),
            "{output:?}"
        );
        if output.status.success() {
            let journal = String::from_utf8(output.stdout).unwrap();
            assert!(
                journal.contains(if gate == Some("1") {
                    "\"mode\":\"apply\""
                } else {
                    "\"mode\":\"report\""
                }),
                "{journal}"
            );
        }
        assert!(!command.arg("--apply").output().unwrap().status.success());
    }
}

/// An explicit apply enrollment cannot override reserved or configured project boundaries.
#[test]
fn service_entry_refuses_protected_enrollment_roots() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap();
    let config = state.join("plangraph");
    fs::create_dir(&config).unwrap();
    fs::write(
        config.join("protected-projects.json"),
        r#"["fixture-project"]"#,
    )
    .unwrap();
    for root in [
        state.join("basic-analysis"),
        state.join("old-basic_analysis-checkout/writers"),
        state.join("fixture-project/writers"),
    ] {
        fs::create_dir_all(&root).unwrap();
        let output = service(&state, Some(&root))
            .env("PG_ENDED_RUN_PROCESS_APPLY", "1")
            .output()
            .unwrap();
        let journal = String::from_utf8(output.stdout).unwrap();
        assert!(!output.status.success(), "{root:?}: {journal}");
        assert!(journal.contains("protected project"), "{journal}");
        assert!(!state.join("ended-run-processes.lock").exists());
    }
}

/// The exact service command reports the fixture's disposition and leaves it running.
#[test]
fn service_entry_reports_without_signalling() {
    use pg_worker_core::run::{group_unix::proc_start_time, record::HELPER_OWNER_ENV};
    use std::{
        io,
        os::unix::process::CommandExt,
        process::Child,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Guard(Child);
    impl Drop for Guard {
        /// Reap only the harmless child spawned by this fixture.
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap();
    let root = state.join("writers");
    let checkout = root.join("lane");
    let record = state.join("runs/run-fixture/record.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::create_dir_all(&checkout).unwrap();

    let mut writer = Command::new("sleep").arg("60").spawn().unwrap();
    let writer_pid = writer.id();
    let writer_start = proc_start_time(Path::new("/proc"), writer_pid).unwrap();
    writer.kill().unwrap();
    writer.wait().unwrap();

    let mut child = Command::new("sleep");
    child
        .arg("60")
        .current_dir(&checkout)
        .env_clear()
        .env(HELPER_OWNER_ENV, &record);
    // SAFETY: the child uses only the async-signal-safe setsid syscall before exec.
    unsafe {
        child.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = Guard(child.spawn().unwrap());
    let pid = child.0.id();
    let ended = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    fs::write(
        &record,
        serde_json::to_vec(&serde_json::json!({
            "run_id": "run-fixture", "host": "fixture", "status": "completed",
            "started": ended - 60.0, "ended": ended, "checkout": checkout,
            "pid": writer_pid, "pid_start": writer_start,
        }))
        .unwrap(),
    )
    .unwrap();

    // setsid leaves cgroup membership intact. The fake backend exercises the
    // candidate path independently of the service or session running this test.
    let cgroups = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
    let protected = cgroups
        .lines()
        .find_map(|line| line.strip_prefix(concat!("0:", ":")))
        .is_none_or(|group| {
            group.ends_with(".service")
                || group
                    .split('/')
                    .any(|part| part.starts_with("session-") && part.ends_with(".scope"))
        });
    let output = service(&state, Some(&root)).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let journal = String::from_utf8(output.stdout).unwrap();
    let rows: Vec<serde_json::Value> = journal
        .lines()
        .map(|line| {
            serde_json::from_str(line.strip_prefix("ended-run-process-reap ").unwrap()).unwrap()
        })
        .collect();
    let fixture = rows
        .iter()
        .find(|row| row["process"]["pid"] == pid)
        .unwrap_or_else(|| panic!("{journal}"));
    assert_eq!(fixture["process"]["argv_head"], "sleep");
    assert!(fixture["process"]["age_secs"].is_number(), "{journal}");
    if protected {
        assert_eq!(fixture["outcome"], "protected", "{journal}");
        assert!(fixture["process"]["run_id"].is_null(), "{journal}");
    } else {
        assert_eq!(fixture["outcome"], "would-stop", "{journal}");
        assert_eq!(fixture["process"]["run_id"], "run-fixture", "{journal}");
    }
    assert!(
        !rows.iter().any(|row| row["outcome"] == "intent"),
        "{journal}"
    );
    assert!(child.0.try_wait().unwrap().is_none(), "{journal}");
}

/// The detached fixture, held by its pidfd: once it is gone its number may belong to another
/// process, which the teardown must not reach.
struct Orphan(OwnedFd);

impl Orphan {
    fn hold(pid: i32) -> Self {
        // SAFETY: pidfd_open takes a PID and flags.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        assert!(fd >= 0, "{}", std::io::Error::last_os_error());
        // SAFETY: a successful pidfd_open returned a descriptor nothing else owns.
        Self(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    /// A pidfd reads as ready once its process has exited.
    fn exited(&self) -> bool {
        let mut fd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd and no wait.
        unsafe { libc::poll(&mut fd, 1, 0) == 1 }
    }
}

impl Drop for Orphan {
    fn drop(&mut self) {
        // SAFETY: the descriptor is live; a null siginfo sends the plain signal.
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
    }
}

/// The scheduled command finds probe folders by itself: it removes a leftover one, and it
/// finds the detached child whose folder is already gone.
#[test]
fn service_entry_ends_probe_orphans_and_removes_leftover_probe_folders() {
    use std::{thread, time::Duration};
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap();
    let roots = state.join("writers");
    let probes = state.join("tmp");
    let leftover = probes.join("plangraph-leg-probe-leftover");
    let gone = probes.join("plangraph-leg-probe-gone");
    for folder in [&roots, &leftover, &gone] {
        fs::create_dir_all(folder).unwrap();
    }
    let started = Command::new("sh")
        .args(["-c", "setsid sleep 60 >/dev/null 2>&1 & echo $!"])
        .current_dir(&gone)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    let pid: i32 = String::from_utf8(started.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let orphan = Orphan::hold(pid);
    fs::remove_dir(&gone).unwrap();
    thread::sleep(Duration::from_secs(4));

    let output = service(&state, Some(&roots))
        .env("TMPDIR", &probes)
        .env("PG_ENDED_RUN_PROCESS_MIN_AGE_SECS", "3")
        .env("PG_ENDED_RUN_PROCESS_APPLY", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let journal = String::from_utf8(output.stdout).unwrap();
    let rows: Vec<serde_json::Value> = journal
        .lines()
        .map(|line| {
            serde_json::from_str(line.strip_prefix("ended-run-process-reap ").unwrap()).unwrap()
        })
        .collect();
    let outcomes: Vec<_> = rows
        .iter()
        .filter(|row| row["process"]["pid"] == pid)
        .filter_map(|row| row["outcome"].as_str())
        .collect();
    // Whether this runner's session or service keeps the orphan is its own affair; the real
    // stop is proven beside the reaper. What the command says must be what happened.
    match outcomes.as_slice() {
        ["protected"] => assert!(!orphan.exited(), "{journal}"),
        ["intent", "stopped"] => assert!(orphan.exited(), "{journal}"),
        _ => panic!("{outcomes:?}: {journal}"),
    }
    assert!(!leftover.exists(), "{journal}");
    assert!(
        rows.iter().any(|row| row["outcome"] == "removed"
            && row["probe_folder"] == "plangraph-leg-probe-leftover"),
        "{journal}"
    );
}
