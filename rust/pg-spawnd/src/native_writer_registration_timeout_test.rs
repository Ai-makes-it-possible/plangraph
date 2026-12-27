//! Exercise registration rollback after Keeper grants a claim but its reply misses the cutoff.
use super::*;
use pg_worker_core::{executable_test_support::write_private_executable, git_test_support};
use std::{fs, process::Command};

/// Publish a starter record and a request the real supervisor can open.
fn pending_start(state: &Path, remaining: Duration) -> (std::path::PathBuf, Value) {
    let directory = run_dir(state, "run-handoff").unwrap();
    let path = directory.join("record.json");
    let cutoff = monotonic_nanos().unwrap() + remaining.as_nanos() as u64;
    let pending = json!({"run_id":"run-handoff","run_kind":"native-codex","status":"running",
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

/// A saved abort refuses the real supervisor, and an earlier handoff keeps its owner.
#[test]
fn startup_abort_and_supervisor_handoff_have_one_winner() {
    use crate::native_writer_host::take_supervisor;
    for handoff_first in [true, false] {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        let (path, pending) = pending_start(state, Duration::from_secs(5));
        let owned = handoff_first.then(|| {
            take_supervisor(state, &path).unwrap();
            read_json(&path).unwrap()
        });
        let mut stopped = false;
        let result = abort_start(
            state,
            &path,
            &pending,
            ADMISSION_TIMEOUT,
            Instant::now() + Duration::from_secs(1),
            || stopped = true,
        )
        .unwrap();
        if let Some(owned) = owned {
            assert_eq!(result, owned);
            assert!(!stopped);
        } else {
            assert!(stopped);
            assert_eq!(result["status"], "failed");
            assert_eq!(
                take_supervisor(state, &path).unwrap_err(),
                result["reason"].as_str().unwrap()
            );
            // Leave the abort journaled with its projection still pending, as after a crash.
            let watermark = state.join("run-lifecycle/published");
            let completed: u64 = fs::read_to_string(&watermark).unwrap().parse().unwrap();
            fs::write(watermark, (completed - 1).to_string()).unwrap();
            write(&path, &pending).unwrap();
            assert_eq!(
                take_supervisor(state, &path).unwrap_err(),
                "writer no longer awaits its supervisor"
            );
            assert_eq!(read_json(&path).unwrap(), result);
        }
    }
}

/// A future UTC cutoff cannot substitute for a live cutoff on the current boot.
#[test]
fn startup_cutoff_refuses_late_supervisor_before_steps() {
    let state = tempfile::tempdir().unwrap();
    let (path, mut pending) = pending_start(state.path(), Duration::from_secs(60));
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
fn startup_abort_reaps_child_when_admission_lock_times_out() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let (path, pending) = pending_start(state, Duration::ZERO);
    let lock = crate::state::writer_admission_lock_for(state, Duration::ZERO).unwrap();
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let result = abort_start(
        state,
        &path,
        &pending,
        ADMISSION_TIMEOUT,
        Instant::now() + Duration::from_millis(50),
        || {
            child.kill().unwrap();
            child.wait().unwrap();
        },
    );
    let reaped = child.try_wait().unwrap().is_some();
    if !reaped {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    drop(lock);
    assert!(reaped);
    assert_eq!(result.unwrap(), pending);
    assert!(crate::native_writer_host::take_supervisor(state, &path).is_err());
    assert!(!path.with_file_name("batch-brief.md").exists());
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

#[test]
fn a_forwarded_refusal_cannot_be_replaced_by_a_late_registration() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let directory = run_dir(state, "run-refused").unwrap();
    let path = directory.join("record.json");
    let refused = json!({"run_id":"run-refused", "status":"refused", "ended":2});
    crate::records::save_initial_receipt(state, &directory, &refused, Duration::ZERO).unwrap();
    let pending = json!({"run_id":"run-refused", "status":"running"});
    let error = save_launch(
        state,
        &directory,
        &json!({"prompt":"work"}),
        &json!({}),
        pending,
    )
    .unwrap_err();
    assert!(error.contains("launch run id already exists"));
    assert_eq!(read_json(&path).unwrap(), refused);
    assert!(!directory.join("native-request.json").exists());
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

/// A timed-out registration recovers its exact request and returns the acquired epoch.
#[test]
fn timed_out_registration_returns_the_claim_when_keeper_answers() {
    const FIXTURE: &str = "PG_REGISTRATION_TIMEOUT_FIXTURE";
    let Some(state) = env::var_os(FIXTURE) else {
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
        test -f fast-claim || exec sleep 120
    fi
    test "$PG_IDEMPOTENCY_KEY" = "$(cat request)" || exit 98
    printf '%s' '{"results":[{"key":"demo:ONE","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}';;
release)
    test "$PG_EPOCH" = 7 && test "$3" = demo:ONE || exit 97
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
        let test = format!(
            "{module}::timed_out_registration_returns_the_claim_when_keeper_answers",
            module = module_path!().split_once("::").unwrap().1
        );
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args(["--exact", &test])
            .env(FIXTURE, state.path())
            .env("PATH", paths)
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", token)
            .env_remove(crate::adapter::BATCH_ADAPTER_UNTIL)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let output = pg_worker_core::executable_test_support::spawn(&mut command)
            .unwrap()
            .wait_with_output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(state.path().join("verified").is_file(), "{output:?}");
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
    let mut request = json!({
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

    // The monotonic work window stays open while the target's suspend-aware clock advances.
    fs::write(state.join("fast-claim"), []).unwrap();
    let boot = boot_id().unwrap();
    request["places"] = json!(1);
    request["record"] = json!({"run_id":"run-suspended", "status":"running",
        "run_kind":"native-codex", "role":"implement", "started":pg_worker_core::run::finalize::now()});
    request["record"]["registration_forwarded_cutoff"] = json!(format!("{boot}:100:90"));
    let args = serde_json::from_value(request.clone()).unwrap();
    let deadline = super::super::AdmissionDeadline {
        work: Instant::now() + Duration::from_secs(60),
        end: Instant::now() + Duration::from_secs(105),
    };
    let registered = register_before(state, &request, &args, admit, deadline).unwrap();
    let record = &registered["registration"][0];
    let path = run_dir(state, "run-suspended").unwrap().join("record.json");
    let remaining = |boot, seconds| {
        move |value: &str| {
            super::super::forward::target_remaining_at(value, boot, Duration::from_secs(seconds))
        }
    };
    check_forwarded_cutoff(record, remaining(&boot, 100)).unwrap();
    assert!(check_forwarded_cutoff(record, remaining("another-boot", 100)).is_err());
    assert!(state.join("held").exists());
    let refused = handoff(state, &path, record, deadline, || {
        spawn_supervisor(&path, || {
            check_forwarded_cutoff(record, remaining(&boot, 190))
        })
    })
    .unwrap();
    assert!(Instant::now() < deadline.work);
    assert_eq!(refused["status"], "refused");
    assert_eq!(refused["reason"], ADMISSION_TIMEOUT);
    assert!(awaiting_supervisor(&refused));
    assert_eq!(read_json(&path).unwrap(), refused);
    assert!(!state.join("held").exists());

    request["record"]["run_id"] = json!("run-suspendedwrite");
    request["card"]["batch_id"] = json!("pick-suspended-write");
    let args = serde_json::from_value(request.clone()).unwrap();
    let registration = register_before(state, &request, &args, admit, deadline).unwrap();
    let pending = &registration["registration"][0];
    let path = run_dir(state, "run-suspendedwrite")
        .unwrap()
        .join("record.json");
    assert!(state.join("held").exists());
    let error = crate::native_writer_host::take_supervisor_with(state, &path, |row| {
        let published = read_json(&path).unwrap();
        let seconds = if published["supervisor_pid"] == pending["supervisor_pid"] {
            100
        } else {
            assert_eq!(published["supervisor_pid"], std::process::id());
            190
        };
        check_forwarded_cutoff(row, remaining(&boot, seconds))
    })
    .unwrap_err();
    assert_eq!(error, ADMISSION_TIMEOUT);
    let ended = read_json(&path).unwrap();
    assert_eq!(ended["status"], "refused");
    assert_eq!(ended["reason"], ADMISSION_TIMEOUT);
    assert!(ended["ended"].is_number());
    assert!(!state.join("held").exists());
    assert!(!path.with_file_name("batch-brief.md").exists());
    fs::write(state.join("verified"), []).unwrap();
}
