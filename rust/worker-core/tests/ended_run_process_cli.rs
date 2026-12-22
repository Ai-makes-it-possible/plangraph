#![cfg(target_os = "linux")]

use std::{fs, process::Command};

/// The shipped service uses a separate report-first gate for process cleanup.
#[test]
fn service_entry_uses_independent_apply_gate() {
    let unit = include_str!("../../../deploy/systemd/pg-disk-hygiene.service");
    let pre = unit
        .find(" --reap-ended-processes")
        .expect("process pre-start");
    assert!(pre < unit.find("ExecStart=").unwrap());
    let state = tempfile::tempdir().unwrap();
    let roots = state.path().join("writers");
    fs::create_dir(&roots).unwrap();

    for gate in [None, Some("0"), Some("1"), Some("invalid")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-disk-hygiene"));
        command
            .env("PLANGRAPH_SPAWN_STATE", state.path())
            .env("PG_ENDED_RUN_PROCESS_ROOTS", &roots)
            .env("PG_ENDED_RUN_PROCESS_MIN_AGE_SECS", "3600")
            .env_remove("PG_ENDED_RUN_PROCESS_APPLY")
            .env_remove("PG_ENDED_RUN_PROCESS_ORPHANS")
            .arg("--reap-ended-processes");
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
        let output = Command::new(env!("CARGO_BIN_EXE_pg-disk-hygiene"))
            .arg("--reap-ended-processes")
            .env("XDG_CONFIG_HOME", &state)
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("PG_ENDED_RUN_PROCESS_ROOTS", &root)
            .env("PG_ENDED_RUN_PROCESS_MIN_AGE_SECS", "3600")
            .env("PG_ENDED_RUN_PROCESS_APPLY", "1")
            .env_remove("PG_ENDED_RUN_PROCESS_ORPHANS")
            .output()
            .unwrap();
        let journal = String::from_utf8(output.stdout).unwrap();
        assert!(!output.status.success(), "{root:?}: {journal}");
        assert!(journal.contains("protected project"), "{journal}");
        assert!(!state.join("ended-run-processes.lock").exists());
    }
}

/// The exact service command reports a proven fixture identity without signalling it.
#[test]
fn service_entry_reports_without_signalling() {
    use pg_worker_core::run::{group_unix::proc_start_time, record::HELPER_OWNER_ENV};
    use std::{
        io,
        os::unix::process::CommandExt,
        path::Path,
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

    let output = Command::new(env!("CARGO_BIN_EXE_pg-disk-hygiene"))
        .arg("--reap-ended-processes")
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .env("PG_ENDED_RUN_PROCESS_ROOTS", &root)
        .env("PG_ENDED_RUN_PROCESS_MIN_AGE_SECS", "3600")
        .env("HOST_LINK_ID", "fixture")
        .env_remove("PG_ENDED_RUN_PROCESS_APPLY")
        .env_remove("PG_ENDED_RUN_PROCESS_ORPHANS")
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
    assert!(
        rows.iter().any(|row| row["outcome"] == "would-stop"
            && row["process"]["pid"] == pid
            && row["process"]["run_id"] == "run-fixture"
            && row["process"]["argv_head"] == "sleep"
            && row["process"]["age_secs"].is_number()),
        "{journal}"
    );
    assert!(child.0.try_wait().unwrap().is_none(), "{journal}");
}
