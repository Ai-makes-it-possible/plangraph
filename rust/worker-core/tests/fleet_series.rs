use pg_worker_core::fleet_series::{annotate, summarize, Sample};
use pg_worker_core::run::record::{RunRecord, Status};
use serde_json::json;

/// The rollout version probe works in an empty home and leaves it empty.
#[test]
fn version_works_without_host_configuration() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_pg-fleet-series"))
            .args(args)
            .env_clear()
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .current_dir(home.path())
            .output()
            .unwrap()
    };
    let output = run(&["--version"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        concat!("pg-fleet-series ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
    assert!(std::fs::read_dir(home.path()).unwrap().next().is_none());
    for args in [
        &[][..],
        &["unknown"][..],
        &["--version", "extra"],
        &["sample", "extra"],
        &["observe"],
        &["observe", "fern", "extra"],
        &["observe", ""],
        &["observe", "--version"],
        &["observe", "../fern"],
    ] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(
            output.stderr,
            b"pg-fleet-series: usage: pg-fleet-series sample | observe HOST-ID\n"
        );
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(std::fs::read_dir(home.path()).unwrap().next().is_none());
    }
}

/// Run the observer with only the timer's file and no inherited state override.
#[cfg(target_os = "linux")]
#[test]
fn observer_uses_effective_inventory_without_blocking_the_timer() {
    use std::{
        fs,
        process::{Command, Stdio},
        time::Duration,
    };
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("registry-state");
    let effective = home.path().join("state-override");
    let config = home.path().join(".config/plangraph");
    let run = effective.join("runs/run-occupied");
    let snapshot = state.join("fleet/local.json");
    for dir in [config.as_path(), run.as_path(), snapshot.parent().unwrap()] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-occupied","host":"fern","role":"implement","status":"running"
        })
        .to_string(),
    )
    .unwrap();
    fs::write(config.join("hosts.json"), json!({
        "version":1,"self":"fern","hosts":[{
            "id":"fern","aliases":[],"os":"linux","transport":"local","roles":["implement"],
            "state_dir":state,"warmup":{"warmup_s":1,"ramp_mb":{}},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "session_mb":1,"repos":{}
        }]
    }).to_string()).unwrap();
    fs::write(
        config.join("plangraph.env"),
        format!("PLANGRAPH_SPAWN_STATE=\"{}\"\n", effective.display()),
    )
    .unwrap();
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-fleet-series"));
        command.env_clear().env("HOME", home.path());
        command
    };
    let lock = pg_worker_core::lockfile::try_lock(&snapshot.with_extension("lock"))
        .unwrap()
        .unwrap();
    let observe = || command().args(["observe", "fern"]).output().unwrap();
    std::thread::scope(|scope| {
        let first = scope.spawn(observe);
        let second = observe();
        for reply in [first.join().unwrap(), second] {
            assert!(reply.status.success(), "{reply:?}");
            let row: serde_json::Value = serde_json::from_slice(&reply.stdout).unwrap();
            assert_eq!(row["probe"]["host_id"], "fern");
            assert_eq!(row["running_writers"], 1);
            assert!(row["state_disk_free_bytes"].as_u64().is_some());
        }
    });
    assert!(!snapshot.exists());
    assert_eq!(fs::read_dir(state.join("fleet")).unwrap().count(), 1);

    let mut timer = command()
        .arg("sample")
        .env("PLANGRAPH_SPAWN_STATE", &effective)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let early = timer.try_wait().unwrap();
    drop(lock);
    let reply = timer.wait_with_output().unwrap();
    assert!(early.is_none(), "{reply:?}");
    assert!(reply.status.success(), "{reply:?}");
    let row: serde_json::Value = serde_json::from_slice(&fs::read(&snapshot).unwrap()).unwrap();
    assert_eq!(row["running_writers"], 1);
    let request = effective.join("placement-shadow/implement.json");

    let mut expected = row;
    loop {
        let now = pg_worker_core::fleet_collect::now();
        expected["probe"]["ts_ms"] = json!(now / 60 * 60_000 + 123);
        expected["probe"]["mem_available_mb"] = json!(17);
        expected["state_disk_free_bytes"] = json!(31);
        fs::write(&snapshot, expected.to_string()).unwrap();
        let reply = observe();
        assert!(reply.status.success(), "{reply:?}");
        if pg_worker_core::fleet_collect::now() / 60 == now / 60 {
            let observed: serde_json::Value = serde_json::from_slice(&reply.stdout).unwrap();
            assert_eq!(observed["probe"]["ts_ms"], expected["probe"]["ts_ms"]);
            assert_eq!(observed["probe"]["mem_available_mb"], 17);
            assert_eq!(observed["state_disk_free_bytes"], 31);
            break;
        }
    }

    fs::remove_file(config.join("plangraph.env")).unwrap();
    let mut registry: serde_json::Value =
        serde_json::from_slice(&fs::read(config.join("hosts.json")).unwrap()).unwrap();
    registry["hosts"][0]["env"] = json!({"PLANGRAPH_SPAWN_STATE": effective});
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    fs::remove_file(&snapshot).unwrap();
    fs::remove_file(&request).unwrap();
    let default = home.path().join(".local/state/plangraph");
    fs::create_dir_all(default.join("runs")).unwrap();
    let reply = command().arg("sample").output().unwrap();
    assert!(reply.status.success(), "{reply:?}");
    assert!(default.join("placement-shadow/implement.json").is_file() && !request.exists());
    let reply = observe();
    assert!(reply.status.success(), "{reply:?}");
    let observed: serde_json::Value = serde_json::from_slice(&reply.stdout).unwrap();
    assert_eq!(observed["running_writers"], 0);

    fs::remove_file(&snapshot).unwrap();
    fs::remove_file(snapshot.with_extension("lock")).unwrap();
    fs::remove_dir(state.join("fleet")).unwrap();
    fs::remove_dir(default.join("runs")).unwrap();
    let reply = observe();
    assert!(reply.status.success(), "{reply:?}");
    let observed: serde_json::Value = serde_json::from_slice(&reply.stdout).unwrap();
    assert!(observed["state_disk_free_bytes"].as_u64().is_some());
    assert!(observed["running_writers"].is_null() && !state.join("fleet").exists());
    fs::write(
        config.join("plangraph.env"),
        "PLANGRAPH_SPAWN_STATE=/fixture-a\nPLANGRAPH_SPAWN_STATE=/fixture-b\n",
    )
    .unwrap();
    let reply = observe();
    assert!(!reply.status.success(), "{reply:?}");
    assert!(reply.stdout.is_empty(), "{reply:?}");
}

fn sample(t: u64, oom: u64, sessions: &[&str]) -> Sample {
    serde_json::from_value(json!({"host":"worker", "ts":t, "cpu_load":1.0,
        "mem_avail_mb":8000,"swap_used_mb":0,"psi_mem_avg10":0.0,"disk_pct":30.0,
        "cores":4,"runs":2,"ready":1,"sessions":sessions,"sessions_lost":[],
        "oom_kill":oom,"top_rss":[],"reachable":true}))
    .unwrap()
}

#[test]
fn loss_requires_adjacent_reachable_sample_and_oom_increase() {
    let old = sample(60, 3, &["one", "two"]);
    let mut now = sample(120, 4, &["two"]);
    annotate(&mut now, Some(&old));
    assert_eq!(now.sessions_lost, ["one"]);
    for (t, oom) in [(120, 3), (240, 4), (120, 1)] {
        let mut now = sample(t, oom, &[]);
        annotate(&mut now, Some(&old));
        assert!(now.sessions_lost.is_empty());
    }
}

#[test]
fn summary_counts_gaps_resets_and_idle_ready() {
    let mut rows = vec![
        sample(60, 7, &["one"]),
        sample(120, 9, &[]),
        sample(240, 1, &[]),
    ];
    let old = rows[0].clone();
    annotate(&mut rows[1], Some(&old));
    rows[1].runs = 0;
    rows[2].reachable = false;
    let report = summarize(&rows, 60, 300);
    assert_eq!(report["worker"].oom_kill_delta, 2);
    assert_eq!(report["worker"].sessions_lost, 1);
    assert_eq!(report["worker"].unreachable_minutes, 2);
    assert_eq!(report["worker"].runs_p90, 2);
    assert_eq!(report["worker"].runs_mean, 1.0);
    assert!((report["worker"].idle_with_ready_hours - 1.0 / 60.0).abs() < 0.0001);
}

#[test]
fn terminal_record_uses_its_stored_host() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("fleet")).unwrap();
    let rows = [sample(60, 2, &[]), sample(120, 5, &[])];
    let text = rows
        .iter()
        .map(|r| serde_json::to_string(r).unwrap() + "\n")
        .collect::<String>();
    std::fs::write(tmp.path().join("fleet/worker.ndjson"), text).unwrap();
    let mut record = RunRecord::create(
        tmp.path(),
        "run-abc",
        "worker",
        Default::default(),
        Status::Running,
        60.0,
    )
    .unwrap();
    record.transition(Status::Completed, 120.0).unwrap();
    assert_eq!(record.get("oom_kill_delta"), Some(&json!(3)));
    let mut other = RunRecord::create(
        tmp.path(),
        "run-def",
        "other",
        Default::default(),
        Status::Running,
        60.0,
    )
    .unwrap();
    other.transition(Status::Completed, 120.0).unwrap();
    assert_eq!(other.get("oom_kill_delta"), Some(&json!(null)));
}

#[test]
fn append_bounds_history_and_keeps_oom_baseline() {
    use pg_worker_core::fleet_series::{append, read};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("worker.ndjson");
    let text: String = (0..1441)
        .map(|i| serde_json::to_string(&sample(i * 60, 1, &["lost"])).unwrap() + "\n")
        .collect();
    std::fs::write(&path, text).unwrap();
    let mut now = sample(1441 * 60, 2, &[]);
    append(tmp.path(), &mut now).unwrap();
    let rows = read(&path).unwrap();
    assert_eq!(rows.len(), 1440);
    assert_eq!(rows[0].ts, 120);
    assert_eq!(rows.last().unwrap().ts, now.ts);
    assert_eq!(now.sessions_lost, ["lost"]);
}

#[test]
fn append_reads_only_bounded_tail_and_caps_bytes() {
    use pg_worker_core::fleet_series::{append, read};
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("worker.ndjson");
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(&vec![b'x'; 5 * 1024 * 1024]).unwrap();
    writeln!(file).unwrap();
    let mut old = sample(60, 1, &["lost"]);
    old.sessions.insert("a".repeat(48 * 1024));
    for _ in 0..100 {
        writeln!(file, "{}", serde_json::to_string(&old).unwrap()).unwrap();
    }
    drop(file);
    let mut now = sample(120, 2, &[]);
    append(tmp.path(), &mut now).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() <= 4 * 1024 * 1024);
    assert_eq!(read(&path).unwrap().last().unwrap().ts, 120);
    assert!(now.sessions_lost.iter().any(|s| s == "lost"));
}

#[test]
fn rejected_append_preserves_history() {
    use pg_worker_core::fleet_series::{append, HISTORY_BYTES};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("worker.ndjson");
    append(tmp.path(), &mut sample(60, 1, &[])).unwrap();
    let before = std::fs::read(&path).unwrap();
    let mut huge = sample(120, 2, &[]);
    huge.sessions.insert("x".repeat(HISTORY_BYTES));
    assert!(append(tmp.path(), &mut huge).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(append(
        tmp.path(),
        &mut Sample {
            host: "../escape".into(),
            ..Sample::default()
        }
    )
    .is_err());
    let _guard = pg_worker_core::lockfile::try_lock(&tmp.path().join("worker.lock"))
        .unwrap()
        .unwrap();
    let result = append(tmp.path(), &mut sample(120, 2, &[]));
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn bounded_reads_keep_aligned_tail_and_report_corruption() {
    use pg_worker_core::fleet_series::{read, HISTORY_BYTES};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("worker.ndjson");
    let mut row = sample(60, 1, &[]);
    let base = serde_json::to_vec(&row).unwrap().len();
    // Adding one session adds its quotes and contents to the empty array.
    row.sessions.insert("x".repeat(HISTORY_BYTES - base - 3));
    let bytes = serde_json::to_string(&row).unwrap() + "\n";
    assert_eq!(bytes.len(), HISTORY_BYTES);
    std::fs::write(&path, "obsolete\n".to_owned() + &bytes).unwrap();
    assert_eq!(read(&path).unwrap().len(), 1);
    std::fs::write(&path, "corrupt\n").unwrap();
    assert!(read(&path).is_err());
}

fn finish_run(state: &std::path::Path, started: f64, ended: f64) -> RunRecord {
    let mut record = RunRecord::create(
        state,
        "run-cov",
        "worker",
        Default::default(),
        Status::Running,
        started,
    )
    .unwrap();
    record.transition(Status::Completed, ended).unwrap();
    record
}

#[test]
fn one_sample_before_the_run_is_not_coverage_of_the_run() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("fleet")).unwrap();
    let text = serde_json::to_string(&sample(60, 2, &[])).unwrap() + "\n";
    std::fs::write(tmp.path().join("fleet/worker.ndjson"), text).unwrap();
    let record = finish_run(tmp.path(), 61.0, 120.0);
    assert_eq!(record.get("oom_kill_delta"), Some(&json!(null)));
}

#[cfg(unix)]
#[test]
fn terminal_transition_does_not_block_on_a_fifo_history() {
    use std::os::unix::ffi::OsStrExt;
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("fleet")).unwrap();
    let fifo = tmp.path().join("fleet/worker.ndjson");
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let state = tmp.path().to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let record = finish_run(&state, 60.0, 120.0);
        let _ = tx.send(record.get("oom_kill_delta").cloned());
    });
    let delta = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("terminal transition blocked on the history path");
    assert_eq!(delta, Some(json!(null)));
}

#[cfg(unix)]
#[test]
fn history_symlink_is_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("fleet")).unwrap();
    let real = tmp.path().join("elsewhere.ndjson");
    let text = [sample(60, 2, &[]), sample(120, 5, &[])]
        .iter()
        .map(|r| serde_json::to_string(r).unwrap() + "\n")
        .collect::<String>();
    std::fs::write(&real, text).unwrap();
    std::os::unix::fs::symlink(&real, tmp.path().join("fleet/worker.ndjson")).unwrap();
    assert!(pg_worker_core::fleet_series::read(&tmp.path().join("fleet/worker.ndjson")).is_err());
    let record = finish_run(tmp.path(), 60.0, 120.0);
    assert_eq!(record.get("oom_kill_delta"), Some(&json!(null)));
}
