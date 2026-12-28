//! Exercise registration rollback after Keeper grants a claim but its reply misses the cutoff.
use super::supervisor_handoff::{
    abort_start, await_publication, handoff_channel, release_supervisor,
};
use super::*;
use pg_worker_core::run::chain_record::{self, Admission, Receipt};
use pg_worker_core::{executable_test_support::write_private_executable, git_test_support};
use std::{fs, process::Command};

/// Publish a starter record and a request the real supervisor can open.
fn pending_start(state: &Path, run: &str, remaining: Duration) -> (std::path::PathBuf, Value) {
    let directory = run_dir(state, run).unwrap();
    let path = directory.join("record.json");
    let cutoff = monotonic_nanos().unwrap() + remaining.as_nanos() as u64;
    let pending = json!({"run_id":run,"run_kind":"native-codex","status":"running","host":"fixture",
        "registration_starter_pid":1,"supervisor_pid":1,
        "registration_work_boot_id":boot_id().unwrap(),"registration_work_deadline_ns":cutoff});
    lifecycle::publish(state, &path, &pending).unwrap();
    write(
        &directory.join("native-request.json"),
        &json!({"card":{},"state_root":state,"record_path":path,"prompt":"Plan item: demo:ONE"}),
    )
    .unwrap();
    (path, pending)
}

/// Save the epoch already granted to the startup fixture.
fn admitted_start(state: &Path, run: &str, base: &str) -> (std::path::PathBuf, Value) {
    let (path, pending) = pending_start(state, run, Duration::from_secs(5));
    let receipt: Receipt<Admission> = serde_json::from_value(json!({
        "schema":1,"batch_id":"batch-late","writer_run_id":run,"repository":"example/repo",
        "time":chrono::Utc::now(),"attempt":1,"state":"admitted","items":[{"key":"demo:ONE","revision":"r1"}],
        "epochs":{"demo:ONE":7},"launch_claimed":["demo:ONE"],"claimant":"fixture","computer":"fixture",
        "branch":"refs/heads/lane/fixture","base_commit":base
    })).unwrap();
    chain_record::write(state, &receipt).unwrap();
    fs::write(state.join("held"), []).unwrap();
    (path, pending)
}

/// A journaled abort still refuses a supervisor when the projection is behind.
#[test]
fn startup_abort_survives_a_stale_projection() {
    use crate::native_writer_host::take_supervisor;
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let (path, pending) = pending_start(state, "run-handoff", Duration::from_secs(5));
    let result = abort_start(
        state,
        &path,
        &pending,
        ADMISSION_TIMEOUT,
        Instant::now() + Duration::from_secs(1),
        || {},
    );
    assert_eq!(result["status"], "failed");
    assert_eq!(
        take_supervisor(state, &path, None).unwrap_err(),
        result["reason"].as_str().unwrap()
    );
    let watermark = state.join("run-lifecycle/published");
    let completed: u64 = fs::read_to_string(&watermark).unwrap().parse().unwrap();
    fs::write(watermark, (completed - 1).to_string()).unwrap();
    write(&path, &pending).unwrap();
    assert_eq!(
        take_supervisor(state, &path, None).unwrap_err(),
        result["reason"].as_str().unwrap()
    );
    settle_failed_start(state, &path, result["reason"].as_str().unwrap()).unwrap();
    assert_eq!(read_json(&path).unwrap()["reason"], result["reason"]);
}

/// An unreadable projection still leaves a fence and returns the saved epoch before reaping.
#[test]
fn unreadable_start_record_fences_and_returns_claim() {
    let fixture = test_name("unreadable_start_record_fences_and_returns_claim");
    let Some(state) = keeper_fixture(&fixture) else {
        return;
    };
    let state = Path::new(&state);
    let run = "run-unreadable";
    let (path, pending) = admitted_start(state, run, &"1".repeat(40));
    fs::write(&path, "{").unwrap();
    let result = abort_start(
        state,
        &path,
        &pending,
        ADMISSION_TIMEOUT,
        Instant::now() + Duration::from_secs(5),
        || {
            assert!(path.with_file_name("failed-start.json").is_file());
            assert!(!state.join("held").exists());
        },
    );
    assert_eq!(result["status"], "failed");
    let saved = chain_record::read::<Admission>(state, run)
        .unwrap()
        .unwrap();
    assert_eq!(saved.common.state, "released");
    fs::write(state.join("verified"), []).unwrap();
}

/// The projected PID does not authorize release when writing the watermark fails.
#[test]
fn startup_does_not_confirm_a_failed_watermark_write() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let (path, _) = pending_start(state, "run-handoff", Duration::from_secs(5));
    let watermark = state.join("run-lifecycle/published");
    let (mut launcher, mut supervisor) = handoff_channel().unwrap();
    let (confirmation, result) = std::thread::scope(|scope| {
        let (path, watermark) = (&path, &watermark);
        let child = scope.spawn(move || {
            crate::native_writer_host::take_supervisor_with(
                state,
                path,
                Some(&mut supervisor),
                || {
                    fs::rename(watermark, watermark.with_extension("previous"))?;
                    fs::create_dir(watermark)
                },
            )
        });
        let confirmation =
            await_publication(&mut launcher, Instant::now() + Duration::from_secs(5));
        drop(launcher);
        (confirmation, child.join().unwrap())
    });
    assert!(result.is_err());
    assert!(watermark.is_dir());
    assert_eq!(
        read_json(&path).unwrap()["supervisor_pid"],
        std::process::id()
    );
    assert_eq!(
        confirmation.unwrap_err(),
        "supervisor exited before confirming ownership publication"
    );
    assert!(!path.with_file_name("batch-brief.md").exists());
}

/// An explicit start must refuse even when the cutoff passes inside the ownership write.
#[test]
fn explicit_start_rechecks_the_cutoff_after_publication() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let (path, pending) = pending_start(state, "run-handoff", Duration::from_secs(5));
    let cutoff = pending["registration_work_deadline_ns"].as_u64().unwrap();
    let result = crate::native_writer_host::take_supervisor_with(state, &path, None, || {
        let remaining = cutoff.saturating_sub(monotonic_nanos().unwrap());
        std::thread::sleep(Duration::from_nanos(remaining));
        Ok(())
    });
    assert_eq!(result.unwrap_err(), ADMISSION_TIMEOUT);
    assert_eq!(
        start_failure(&path).unwrap().as_deref(),
        Some(ADMISSION_TIMEOUT)
    );
    let published = lifecycle::page(state, 0).unwrap();
    assert_eq!(
        published["rows"].as_array().unwrap().len(),
        2,
        "{published}"
    );
    settle_failed_start(state, &path, ADMISSION_TIMEOUT).unwrap();
    let journal = lifecycle::page(state, 0).unwrap();
    let rows = journal["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{journal}");
    let ownership = read_json(&state.join("run-lifecycle/2.json")).unwrap();
    assert_eq!(ownership["record"]["supervisor_pid"], std::process::id());
    assert_eq!(rows[2]["status"], "failed", "{journal}");
    let stopped = read_json(&path).unwrap();
    assert_eq!(stopped["reason"], ADMISSION_TIMEOUT);
    assert!(awaiting_supervisor(&stopped));
    assert!(!path.with_file_name("batch-brief.md").exists());
}

/// A cutoff crossed while waiting for the journal must fence the pending start.
#[test]
fn explicit_start_fences_after_waiting_for_the_journal() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let (path, pending) = pending_start(state, "run-handoff", Duration::from_millis(250));
    let journal = pg_worker_core::lockfile::try_lock(&state.join("run-lifecycle/lock"))
        .unwrap()
        .unwrap();
    let result = crate::native_writer_host::take_supervisor(state, &path, None);
    assert_eq!(result.unwrap_err(), ADMISSION_TIMEOUT);
    assert_eq!(
        start_failure(&path).unwrap().as_deref(),
        Some(ADMISSION_TIMEOUT)
    );
    assert_eq!(read_json(&path).unwrap(), pending);
    drop(journal);
    assert_eq!(
        settle_failed_start(state, &path, ADMISSION_TIMEOUT).unwrap()["status"],
        "failed"
    );
}

/// Rollback and direct takeover serialize on the launcher's saved batch identity.
#[test]
fn startup_abort_preserves_a_resumed_owner() {
    use crate::native_writer_host::{lock_batch_launch, take_over_starter};
    let fixture = test_name("startup_abort_preserves_a_resumed_owner");
    let Some(state) = keeper_fixture(&fixture) else {
        return;
    };
    let state = Path::new(&state);
    let deadline = Instant::now() + Duration::from_secs(10);
    let lock = || {
        lock_batch_launch(
            state,
            &json!({"batch_steps":{},"batch_id":"batch-late"}),
            "",
            deadline,
        )
        .unwrap()
    };
    let base = "1".repeat(40);
    let abandoned = |run| {
        let (path, mut record) = admitted_start(state, run, &base);
        let pid = std::process::id();
        let tick =
            pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid).unwrap() + 1;
        record["registration_starter_pid"] = json!(pid);
        record["registration_starter_start"] = json!(tick);
        record["supervisor_pid"] = json!(pid);
        record["supervisor_pid_start"] = json!(tick);
        assert!(check_starter(&record).is_err());
        lifecycle::publish(state, &path, &record).unwrap();
        (path, record)
    };
    let (path, pending) = abandoned("run-rollbackwins");
    let admission = chain_record::read::<Admission>(state, "run-rollbackwins")
        .unwrap()
        .unwrap();
    let rollback = lock();
    std::thread::scope(|scope| {
        let resume = scope.spawn(|| {
            let _owner = crate::writer_control::supervisor_guard(&path).unwrap();
            take_over_starter(state, &path, &admission, &pending, &mut pending.clone())
        });
        assert_eq!(
            resume.join().unwrap().unwrap_err(),
            "writer registration is still active"
        );
        assert_eq!(read_json(&path).unwrap(), pending);
        assert_eq!(
            abort_start(state, &path, &pending, ADMISSION_TIMEOUT, deadline, || {})["status"],
            "failed"
        );
    });
    drop(rollback);
    assert!(!state.join("held").exists());

    let (path, pending) = abandoned("run-resumewins");
    let admission = chain_record::read::<Admission>(state, "run-resumewins")
        .unwrap()
        .unwrap();
    let _owner = crate::writer_control::supervisor_guard(&path).unwrap();
    let mut resumed = pending.clone();
    take_over_starter(state, &path, &admission, &pending, &mut resumed).unwrap();
    let _rollback = lock();
    let returned = abort_start(state, &path, &pending, ADMISSION_TIMEOUT, deadline, || {});
    assert_eq!(returned, resumed);
    assert_eq!(read_json(&path).unwrap(), resumed);
    assert_eq!(start_failure(&path).unwrap(), None);
    assert!(state.join("held").is_file());
    assert_eq!(
        chain_record::read::<Admission>(state, "run-resumewins")
            .unwrap()
            .unwrap(),
        admission
    );
    fs::write(state.join("verified"), []).unwrap();
}

/// A detached replay acknowledges a runner that owns the run before base admission.
#[test]
fn registration_replays_handoff_during_worktree_preparation() {
    let answer = replay_before_base_admission(true);
    assert_eq!(answer["registration"][1], false);
    assert_eq!(answer["registration"][0]["base_admitted"], true);
    assert_eq!(answer["handed_off"], true);
}

/// A detached replay sees a departed pinned supervisor even before its record is settled.
#[test]
fn registration_refuses_handoff_from_a_dead_supervisor() {
    let answer = replay_before_base_admission(false);
    assert_eq!(answer["registration"][1], false);
    assert_eq!(answer["registration"][0]["status"], "failed");
    assert_eq!(answer["registration"][0]["reason"], "orphaned");
    assert!(answer["registration"][0]["base_admitted"].is_null());
    assert_eq!(answer["handed_off"], false);
}

/// Model a live supervisor or a reused PID while its saved run is still preparing the base.
fn replay_before_base_admission(live: bool) -> Value {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let (path, mut running) = pending_start(state, "run-handoff", Duration::from_secs(5));
    let pid = std::process::id();
    let tick = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid).unwrap();
    running["supervisor_pid"] = json!(pid);
    running["supervisor_pid_start"] = json!(tick + u64::from(!live));
    running["batch_steps_file"] = json!(path.with_file_name("batch-steps.json"));
    lifecycle::publish(state, &path, &running).unwrap();
    let card = json!({"batch_steps":{}});
    let request = json!({
        "card":card, "prompt":"Plan item: demo:ONE","start":true,
        "starter_pid":std::process::id(),"record":{"run_id":"run-handoff"},
        "admission_until":monotonic_nanos().unwrap() as f64 / 1e9 + 150.0
    });
    write(
        &path.with_file_name("native-request.json"),
        &json!({
            "card":{"batch_steps":{},"item_keys":["demo:ONE"]},
            "record":{"run_id":"run-handoff"},"prompt":"Plan item: demo:ONE"
        }),
    )
    .unwrap();
    let args = serde_json::from_value(request.clone()).unwrap();
    let answer = register(state, &request, &args, |_, _, _| {
        panic!("replay admitted twice")
    })
    .unwrap();
    assert!(read_json(&path).unwrap()["base_admitted"].is_null());
    answer
}

/// Publication can cross the cutoff; only a release byte lets the supervisor proceed.
#[test]
fn startup_pipe_decides_after_publication() {
    for outcome in ["eof", "late", "released"] {
        let state = tempfile::tempdir().unwrap();
        let (path, pending) = pending_start(state.path(), "run-handoff", Duration::from_secs(5));
        exercise_start_pipe(state.path(), &path, &pending, outcome);
    }
}

/// Hold the journal during the ownership write and drive the launcher decision with a fixed clock.
fn exercise_start_pipe(state: &Path, path: &Path, pending: &Value, outcome: &str) {
    let journal = pg_worker_core::lockfile::try_lock(&state.join("run-lifecycle/lock"))
        .unwrap()
        .unwrap();
    let (mut writer, mut reader) = handoff_channel().unwrap();
    std::thread::scope(|scope| {
        let (started, runner) = std::sync::mpsc::channel();
        let child = scope.spawn(move || {
            let result = crate::native_writer_host::take_supervisor(state, path, Some(&mut reader));
            if result.is_ok() {
                started.send(()).unwrap();
            }
            result
        });
        let wait_until = |predicate: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(2);
            while !predicate() {
                assert!(Instant::now() < end, "{outcome}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_until(&|| path.with_file_name("writer-supervisor.lock").is_file());
        assert_eq!(&read_json(path).unwrap(), pending);
        let cutoff = pending["registration_work_deadline_ns"].as_u64().unwrap();
        let now = if outcome == "late" {
            cutoff
        } else {
            cutoff - 1
        };
        drop(journal);
        if let Err(error) = await_publication(&mut writer, Instant::now() + Duration::from_secs(5))
        {
            drop(writer);
            panic!(
                "{outcome}: {error}, supervisor returned {:?}",
                child.join().unwrap()
            );
        }
        assert!(crate::writer_control::try_supervisor_guard(path)
            .unwrap()
            .is_none());
        assert!(!awaiting_supervisor(&read_json(path).unwrap()));
        assert!(runner.try_recv().is_err());
        if outcome != "eof" {
            let released = release_supervisor(&mut writer, pending, || Ok(now));
            assert_eq!(released.is_ok(), outcome == "released");
        }
        drop(writer);
        assert_eq!(child.join().unwrap().is_ok(), outcome == "released");
        assert_eq!(
            runner.try_iter().count(),
            usize::from(outcome == "released")
        );
        let row = read_json(path).unwrap();
        if outcome != "released" {
            assert_eq!(row["reason"], ABANDONED);
            assert!(awaiting_supervisor(&row));
        }
    });
}

/// A future UTC cutoff cannot substitute for a live cutoff on the current boot.
#[test]
fn startup_cutoff_refuses_late_supervisor_before_steps() {
    let state = tempfile::tempdir().unwrap();
    let (path, mut pending) = pending_start(state.path(), "run-handoff", Duration::from_secs(60));
    pending["registration_work_deadline_ms"] =
        json!(chrono::Utc::now().timestamp_millis() + 60_000);
    let request = path.with_file_name("native-request.json");
    let launch = read_json(&request).unwrap();
    for (field, value) in [
        ("registration_work_deadline_ns", json!(0)),
        ("registration_work_boot_id", json!("different-boot")),
        ("registration_work_deadline_ns", Value::Null),
    ] {
        let mut row = pending.clone();
        row[field] = value;
        write(&path, &row).unwrap();
        let error = crate::native_writer_host::start_registered(&launch, &request).unwrap_err();
        assert_eq!(error, ADMISSION_TIMEOUT);
        assert!(!path.with_file_name("batch-brief.md").exists());
        assert_eq!(read_json(&path).unwrap(), row);
    }
}

/// A lock held through the rollback budget must still leave the child reaped.
#[test]
fn startup_abort_reaps_child_while_admission_lock_is_busy() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let (path, pending) = pending_start(state, "run-handoff", Duration::ZERO);
    let lock = crate::state::writer_admission_lock_for(state, Duration::ZERO).unwrap();
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let result = abort_start(state, &path, &pending, ADMISSION_TIMEOUT, deadline, || {
        child.kill().unwrap();
        child.wait().unwrap();
    });
    let reaped = child.try_wait().unwrap().is_some();
    if !reaped {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    drop(lock);
    assert!(reaped);
    assert!(Instant::now() < deadline);
    assert_eq!(result["status"], "failed");
    assert!(crate::native_writer_host::take_supervisor(state, &path, None).is_err());
    assert!(!path.with_file_name("batch-brief.md").exists());
}

/// A busy batch lock consumes only the remaining work window of registration.
#[test]
fn registration_retains_rollback_budget_when_batch_lock_is_busy() {
    let state = tempfile::tempdir().unwrap();
    let mut request = json!({"record":{"run_id":"run-busy"},"prompt":"Plan item: demo:ONE",
        "card":{"batch_id":"batch-busy","batch_steps":{}}});
    let _lock = crate::native_writer_host::lock_batch_launch(
        state.path(),
        &request["card"],
        request["prompt"].as_str().unwrap(),
        Instant::now(),
    )
    .unwrap();
    let started = Instant::now();
    request["admission_until"] =
        json!(Duration::from_nanos(monotonic_nanos().unwrap()).as_secs_f64() + 60.2);
    let args = serde_json::from_value(request.clone()).unwrap();
    let error = register(state.path(), &request, &args, |_, _, _| {
        panic!("locked registration reached the lane guard")
    })
    .unwrap_err();
    assert!(error.contains("batch admission lock"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!run_dir(state.path(), "run-busy").unwrap().exists());
}

/// Missing, invalid or exhausted caller budgets refuse before checking lanes or writing a claim.
#[test]
fn registration_rejects_an_elapsed_caller_deadline() {
    let state = tempfile::tempdir().unwrap();
    let mut request = json!({
        "record":{"run_id":"run-expired"},
        "prompt":"Plan item: demo:ONE",
        "card":{"batch_steps":{}},
    });
    let far_future = Duration::from_nanos(monotonic_nanos().unwrap()).as_secs_f64() + 190.0;
    for cutoff in [
        None,
        Some(json!("unreadable")),
        Some(json!(0)),
        Some(json!(far_future)),
    ] {
        if let Some(cutoff) = cutoff {
            request["admission_until"] = cutoff;
        }
        let args = serde_json::from_value(request.clone()).unwrap();
        let error = register(state.path(), &request, &args, |_, _, _| {
            panic!("invalid admission reached the lane guard")
        })
        .unwrap_err();
        assert_eq!(error, ADMISSION_TIMEOUT);
    }
    assert_eq!(fs::read_dir(state.path()).unwrap().count(), 0);
}

/// Inventory reconciliation must free a registration whose starter has exited.
#[test]
fn registration_reaps_a_dead_starter_through_writer_capacity() {
    const FIXTURE: &str = "PG_REGISTRATION_STARTER_FIXTURE";
    const CHILD: &str = "PG_REGISTRATION_STARTER_CHILD";
    let run_child = || {
        let mut command = Command::new(env::current_exe().unwrap());
        command.args(["--exact", std::thread::current().name().unwrap()]);
        command
    };
    let Some(path) = env::var_os(FIXTURE) else {
        let state = tempfile::tempdir().unwrap();
        let output = run_child().env(FIXTURE, state.path()).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let path = run_dir(state.path(), "run-starter")
            .unwrap()
            .join("record.json");
        let saved = read_json(&path).unwrap();
        let occupancy =
            decision_before(&json!({"state":state.path(),"places":1}), "capacity", None).unwrap();
        assert_eq!(occupancy, json!([0, 1]));
        assert_eq!(read_json(&path).unwrap()["status"], "failed");
        assert!(saved["supervisor_pid"].is_u64());
        assert!(saved["supervisor_pid_start"].is_u64());
        assert_eq!(
            saved["supervisor_stderr_path"],
            json!(state.path().join("starter.log"))
        );
        return;
    };
    if env::var_os(CHILD).is_none() {
        let output = run_child().env(CHILD, "1").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let state = Path::new(&path);
    let directory = run_dir(state, "run-starter").unwrap();
    let mut record = json!({"run_id":"run-starter","status":"running",
        "run_kind":"native-codex","role":"implement","started":1,
        "supervisor_stderr_path":state.join("starter.log")});
    let work = Instant::now() + Duration::from_secs(15);
    annotate_starter(
        &mut record,
        crate::lane_admit::AdmissionDeadline {
            work,
            end: work + BATCH_ROLLBACK_WINDOW,
        },
    )
    .unwrap();
    save_launch(
        state,
        &directory,
        &json!({"prompt":"work"}),
        &json!({"item_keys":["demo:ONE"]}),
        record,
    )
    .unwrap();
}

/// The journal lock has a shorter wait limit than this explicit launch.
#[test]
fn explicit_start_fences_on_journal_lock_timeout_before_cutoff() {
    let fixture = test_name("explicit_start_fences_on_journal_lock_timeout_before_cutoff");
    let Some(state) = keeper_fixture(&fixture) else {
        return;
    };
    let state = Path::new(&state);
    let (path, mut pending) = admitted_start(state, "run-journaltimeout", &"1".repeat(40));
    pending["registration_work_deadline_ns"] =
        json!(monotonic_nanos().unwrap() + Duration::from_secs(30).as_nanos() as u64);
    lifecycle::publish(state, &path, &pending).unwrap();
    let _journal = pg_worker_core::lockfile::try_lock(&state.join("run-lifecycle/lock"))
        .unwrap()
        .unwrap();
    let error = crate::native_writer_host::take_supervisor(state, &path, None).unwrap_err();
    assert!(
        error.contains("lock not acquired before the deadline"),
        "{error}"
    );
    assert!(check_supervisor_cutoff(&pending).is_ok());
    assert_eq!(
        start_failure(&path).unwrap().as_deref(),
        Some(error.as_str())
    );
    assert!(!state.join("held").exists());
    assert_eq!(
        chain_record::read::<Admission>(state, "run-journaltimeout")
            .unwrap()
            .unwrap()
            .common
            .state,
        "released"
    );
    fs::write(state.join("verified"), []).unwrap();
}

/// A failed handoff returns an epoch without replaying a ready but unpublished journal row.
#[test]
fn startup_rollback_leaves_journal_recovery_to_maintenance() {
    let fixture = test_name("startup_rollback_leaves_journal_recovery_to_maintenance");
    let Some(state) = keeper_fixture(&fixture) else {
        return;
    };
    let state = Path::new(&state);
    let (path, mut pending) = admitted_start(state, "run-deferred", &"1".repeat(40));
    pending["role"] = json!("implement");
    pending["item_key"] = json!("demo:ONE");
    lifecycle::publish(state, &path, &pending).unwrap();
    assert_eq!(pg_spawnd::lane_guard::scan_runs(state).records.len(), 1);
    let journal = state.join("run-lifecycle");
    let published = journal.join("published");
    let before = fs::read_to_string(&published).unwrap();
    let next: u64 = before.parse::<u64>().unwrap() + 1;
    let mut unpublished = read_json(&journal.join(format!("{before}.json"))).unwrap();
    unpublished["record"]["unpublished_fixture"] = json!(true);
    write(&journal.join(format!("{next}.json")), &unpublished).unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    let failed = abort_start(state, &path, &pending, ADMISSION_TIMEOUT, deadline, || {});
    assert_eq!(failed["status"], "failed");
    assert!(!state.join("held").exists());
    assert_eq!(fs::read_to_string(&published).unwrap(), before);
    assert_eq!(read_json(&path).unwrap(), pending);
    assert!(pg_spawnd::lane_guard::scan_runs(state).records.is_empty());
    crate::native_writer_host::maintain_batch_claim(state, "run-deferred", &path).unwrap();
    let settled = read_json(&path).unwrap();
    assert_eq!(settled["reason"], failed["reason"]);
    assert_eq!(settled["unpublished_fixture"], true);
    assert_eq!(start_failure(&path).unwrap(), None);

    // A rollback before supervisor publication also defers its release notification.
    let (path, _) = admitted_start(state, "run-prepublication", &"1".repeat(40));
    let before_release = fs::read_to_string(&published).unwrap();
    let card = json!({"push_ref":"refs/heads/lane/fixture",
        "batch_steps":{"repo":"example/repo","base":"1".repeat(40)}});
    crate::native_writer_host::abort_batch_launch(
        state,
        "run-prepublication",
        &card,
        &["demo:ONE".into()],
        ADMISSION_TIMEOUT,
        deadline,
    )
    .unwrap();
    assert!(!state.join("held").exists());
    assert_eq!(fs::read_to_string(&published).unwrap(), before_release);
    crate::native_writer_host::maintain_batch_claim(state, "run-prepublication", &path).unwrap();
    assert_ne!(fs::read_to_string(&published).unwrap(), before_release);
    fs::write(state.join("verified"), []).unwrap();
}

/// Name the test for an isolated process with its own Keeper executable and environment.
fn test_name(name: &str) -> String {
    format!("{}::{name}", module_path!().split_once("::").unwrap().1)
}

/// Reenter one test with the fixture's Keeper command and exact-grant release check.
fn keeper_fixture(test: &str) -> Option<std::ffi::OsString> {
    const FIXTURE: &str = "PG_REGISTRATION_TIMEOUT_FIXTURE";
    if let Some(state) = env::var_os(FIXTURE) {
        Some(state)
    } else {
        let state = tempfile::tempdir().unwrap();
        let token = state.path().join("token");
        fs::write(&token, "fixture-token").unwrap();
        let paths = env::join_paths(
            std::iter::once(state.path().to_owned())
                .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
        )
        .unwrap();
        write_private_executable(
            state.path().join("pg"),
            r#"#!/bin/sh
cd "${0%/*}" || exit 90
case "$1" in
whoami) printf '%s' '{"name":"fixture"}';;
claim-batch)
    if [ ! -f held ]; then
        printf '%s' "$PG_IDEMPOTENCY_KEY" > request
        touch held
        exec sleep 120
    fi
    test "$PG_IDEMPOTENCY_KEY" = "$(cat request)" || exit 98
    printf '%s' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}';;
release)
    test "$PG_EPOCH" = 7 && test "$3" = demo:ONE || exit 97
    if [ -f fail-release-once ]; then
        rm fail-release-once
        exec sleep 120
    fi
    rm held
    printf '{}';;
*) exit 99;;
esac
"#,
        );
        write_private_executable(
            state.path().join("curl"),
            r#"#!/bin/sh
for arg do target=$arg; done
case "$target" in
*/snapshot) printf '%s' '{"items":[{"key":"demo:ONE","state":"claimed","claimed_by":"fixture","epoch":7,"lease_until":"2099-01-01T00:00:00Z","updated_at":"r1"}]}';;
*) exit 99;;
esac
"#,
        );
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args(["--exact", test])
            .env(FIXTURE, state.path())
            .env("PATH", paths)
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", token)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let output = pg_worker_core::executable_test_support::spawn(&mut command)
            .unwrap()
            .wait_with_output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(state.path().join("verified").is_file(), "{output:?}");
        None
    }
}

/// A timed-out registration recovers its exact request and returns the acquired epoch.
#[test]
fn timed_out_registration_returns_the_claim_when_keeper_answers() {
    let fixture = test_name("timed_out_registration_returns_the_claim_when_keeper_answers");
    let Some(state) = keeper_fixture(&fixture) else {
        return;
    };
    let state = Path::new(&state);
    let clone = git_test_support::main_checkout();
    let repo = clone.path();
    let origin = "https://github.com/example/repo.git";
    assert!(git_test_support::command(repo)
        .args(["remote", "add", "origin", origin])
        .status()
        .unwrap()
        .success());
    let base = git_test_support::command(repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let base = std::str::from_utf8(&base.stdout).unwrap().trim();
    let request = json!({
        "record":{"run_id":"run-timeout"},
        "prompt":"Plan item: demo:ONE",
        "card":{"repo":repo, "push_ref":"refs/heads/lane/fixture",
            "batch_steps":{"repo":"example/repo","base":base,"origin":origin}}
    });
    let admit = |_: &Path, args: &super::super::Args, _: Instant| {
        let mut args = args.clone();
        args.get_mut("card").unwrap()["item_keys"] = json!(["demo:ONE"]);
        Ok(args)
    };
    let args = serde_json::from_value(request.clone()).unwrap();
    let now = Instant::now();
    let deadline = super::super::AdmissionDeadline {
        work: now + Duration::from_secs(5),
        // Keeper replay and release need their own margin when the test runner is busy.
        end: now + Duration::from_secs(65),
    };
    let error = register_before(state, &request, &args, admit, deadline).unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    assert!(state.join("request").is_file());
    assert!(!state.join("held").exists());
    let directory = run_dir(state, "run-timeout").unwrap();
    assert!(!directory.join("pending-batch-claim.json").exists());
    assert!(!directory.join("record.json").exists());
    assert!(Instant::now() < deadline.end);

    // A stopped supervisor returns its admitted epoch even while the lifecycle journal is locked.
    let (path, pending) = admitted_start(state, "run-handoff", base);
    let _admission = crate::state::writer_admission_lock_for(state, Duration::ZERO).unwrap();
    let journal = pg_worker_core::lockfile::try_lock(&state.join("run-lifecycle/lock"))
        .unwrap()
        .unwrap();
    let rollback = Instant::now() + Duration::from_secs(5);
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let mut held_during_reap = true;
    let failed = abort_start(state, &path, &pending, ADMISSION_TIMEOUT, rollback, || {
        held_during_reap = state.join("held").exists();
        child.kill().unwrap();
        child.wait().unwrap();
    });
    assert!(
        !held_during_reap,
        "rollback entered child cleanup before returning the epoch"
    );
    assert!(Instant::now() < rollback);
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["run_id"], "run-handoff");
    assert!(child.try_wait().unwrap().is_some());
    assert!(!state.join("held").exists());
    assert_eq!(read_json(&path).unwrap(), pending);
    let status = crate::records::read_local_record(state, "run-handoff")
        .map_err(super::super::admission_message)
        .unwrap();
    assert_eq!(status["run_id"], failed["run_id"]);
    assert_eq!(status["reason"], failed["reason"]);
    assert_eq!(
        crate::native_writer_host::take_supervisor(state, &path, None).unwrap_err(),
        failed["reason"].as_str().unwrap()
    );
    drop(journal);
    assert_eq!(
        chain_record::read::<Admission>(state, "run-handoff")
            .unwrap()
            .unwrap()
            .common
            .state,
        "released"
    );
    assert!(Instant::now() < rollback);
    crate::native_writer_host::maintain_batch_claim(state, "run-handoff", &path).unwrap();
    assert_eq!(read_json(&path).unwrap()["reason"], failed["reason"]);

    for (run, legacy) in [
        ("run-retryfirst", true),
        ("run-watchfirst", false),
        ("run-watchlegacy", true),
    ] {
        let (path, pending) = admitted_start(state, run, base);
        fs::write(state.join("fail-release-once"), []).unwrap();
        let late = Instant::now() + Duration::from_secs(1);
        let failed = abort_start(state, &path, &pending, ADMISSION_TIMEOUT, late, || {});
        assert_eq!(failed["status"], "failed");
        assert!(state.join("held").exists());
        if legacy {
            // Exercise an earlier version's terminal receipt, which had no separate fence.
            settle_failed_start(state, &path, failed["reason"].as_str().unwrap()).unwrap();
            fs::remove_file(path.with_file_name("failed-start.json")).unwrap();
            fs::create_dir(path.with_file_name("writer-supervisor.lock")).unwrap();
        }
        if run == "run-retryfirst" {
            retry_batch_after_failed_launch(state, request.clone());
        } else {
            crate::native_writer_host::maintain_batch_claim(state, run, &path).unwrap();
        }
        assert!(!state.join("held").exists());
        assert_eq!(
            chain_record::read::<Admission>(state, run)
                .unwrap()
                .unwrap()
                .common
                .state,
            "released"
        );
    }
    fs::write(state.join("verified"), []).unwrap();
}

/// Check the registration retry reaches admission only after returning the old epoch.
fn retry_batch_after_failed_launch(state: &Path, mut retry: Value) {
    retry["record"]["run_id"] = json!("run-retry");
    retry["card"]["batch_id"] = json!("batch-late");
    let args = serde_json::from_value(retry.clone()).unwrap();
    let now = Instant::now();
    let result = register_before(
        state,
        &retry,
        &args,
        |_, _, _| {
            assert!(!state.join("held").exists());
            Err(ToolError::Value(
                "replacement reached lane admission".into(),
            ))
        },
        super::super::AdmissionDeadline {
            work: now + Duration::from_secs(5),
            end: now + Duration::from_secs(15),
        },
    );
    assert_eq!(result.unwrap_err(), "replacement reached lane admission");
    assert!(!run_dir(state, "run-retry")
        .unwrap()
        .join("record.json")
        .exists());
}
