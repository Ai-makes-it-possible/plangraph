#![cfg(target_os = "linux")]

#[path = "../../test_support/python.rs"]
mod test_python;

#[path = "preflight_cargo_admission/fixture.rs"]
mod fixture;

#[path = "preflight_cargo_admission/regressions.rs"]
mod regressions;

#[path = "preflight_cargo_admission/command_cases.rs"]
mod command_cases;

use fixture::{script, Fixture};
use pg_worker_core::cargo_cache;
use std::{
    fs,
    os::{fd::AsRawFd, unix::process::ExitStatusExt},
    path::Path,
    process::Command,
    time::Duration,
};

/// Disk refusal belongs to the native admission and never starts a compiler.
#[test]
fn policy_cap_refusal_is_recorded_before_start() {
    let fixture = Fixture::new();
    let run = fixture.start_configured("capped", "", &fixture.head, true, |cmd| {
        cmd.env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0");
    });
    let row = run.row("terminal", "admission_failed");
    assert_eq!(row["step"], "policy_build");
    assert!(row["pid"].is_null());
    let (status, rows, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    assert!(
        detail.contains("pg-policy build: cargo_target_cap"),
        "{detail}"
    );
    assert!(!fixture.dir.path().join("capped.children").exists());
}

/// Reject cap growth after the compiler reaps and remove the native staging directory.
#[test]
fn policy_cap_growth_refuses_and_cleans_the_native_session() {
    let fixture = Fixture::new();
    let scratch = fixture.dir.path().join("scratch");
    fs::create_dir(&scratch).unwrap();
    let run = fixture.start_configured("growth", "cap", &fixture.head, true, |cmd| {
        cmd.env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0.001")
            .env("TMPDIR", &scratch);
    });
    let active = run.row("active", "spawned");
    let terminal = run.row("terminal", "admission_failed");
    assert_eq!(terminal["request_id"], active["request_id"]);
    assert_eq!(terminal["pid"], active["pid"]);
    assert_eq!(terminal["exit_code"], 0);
    assert!(terminal["child_exit_ns"].is_u64());
    let (status, rows, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    assert!(
        detail.contains("pg-policy build: cargo_target_cap"),
        "{detail}"
    );
    assert_eq!(fs::read_dir(scratch).unwrap().count(), 0);
    assert!(cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .is_some());
}

/// A successful Cargo exit cannot report a staged policy without a usable artifact.
#[test]
fn policy_missing_artifact_is_a_staging_failure() {
    let fixture = Fixture::new();
    let run = fixture.start("missing", "missing", &fixture.head);
    let active = run.row("active", "spawned");
    let terminal = run.row("terminal", "staging_failed");
    assert_eq!(terminal["request_id"], active["request_id"]);
    assert_eq!(terminal["exit_code"], 0);
    let (status, rows, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    assert!(
        detail.contains("pg-policy build reported no usable executable"),
        "{detail}"
    );
}

/// Hold the artifact open until staging tries to read it and probe the real target lock.
#[test]
fn policy_staging_keeps_the_compiler_lease_exclusive() {
    let fixture = Fixture::new();
    let artifact = fixture.cached_policy();
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    script(&artifact, "echo staged policy ran");
    let run = fixture.start("stage", "stage", &fixture.head);
    let active = run.row("active", "spawned");
    assert_eq!(active["step"], "policy_build");

    let source = fs::OpenOptions::new().write(true).open(artifact).unwrap();
    // SAFETY: source is an owned, writable fixture file. The kernel breaks this
    // write lease when the staging process tries to open it for reading.
    assert_ne!(
        unsafe { libc::fcntl(source.as_raw_fd(), libc::F_SETLEASE, libc::F_WRLCK) },
        -1,
        "{}",
        std::io::Error::last_os_error()
    );
    let mut observer = Command::new("sleep").arg("10").spawn().unwrap();
    // SAFETY: use the live fixture child as the SIGIO recipient. Its default
    // disposition exits on the notification without signalling the test harness.
    assert_ne!(
        unsafe { libc::fcntl(source.as_raw_fd(), libc::F_SETOWN, observer.id() as i32) },
        -1,
        "{}",
        std::io::Error::last_os_error()
    );
    fixture.release("stage");
    let signal = observer.wait().unwrap().signal();
    let writer_excluded = cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .is_none();
    let reader_excluded = cargo_cache::try_shared_lease(&fixture.target())
        .unwrap()
        .is_none();
    drop(source);

    assert_eq!(
        signal,
        Some(libc::SIGIO),
        "staging never opened the policy artifact"
    );
    assert!(
        writer_excluded,
        "staging released the target to another writer"
    );
    assert!(reader_excluded, "staging downgraded the compiler lease");
    let terminal = run.row("terminal", "completed");
    assert_eq!(terminal["request_id"], active["request_id"]);
    assert_eq!(terminal["exit_code"], 0);
    let (status, _, detail) = run.finish();
    assert!(
        status.success() && detail.contains("staged policy ran"),
        "{detail}"
    );
    assert!(cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .is_some());
}

/// A busy cached read promptly falls through to a bounded compiler wait.
#[test]
fn busy_cached_policy_read_falls_back_without_running_cargo() {
    let mut fixture = Fixture::new();
    fixture.base.clone_from(&fixture.head);
    let artifact = fixture.cached_policy();
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    script(&artifact, "echo cached policy ran");

    let holder = cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .unwrap();
    let busy = fixture.start_configured("busy", "", &fixture.head, true, |command| {
        command.env("PLANGRAPH_CARGO_LEASE_WAIT_SECS", "2");
    });
    // This fixture's target is inside its disposable checkout, so trimming
    // refuses it immediately. A blocking cached read would consume five seconds
    // before the native compiler admission could report this wait.
    let wait = busy.row_within("wait", "target_busy", Duration::from_secs(4));
    let terminal = busy.row("terminal", "lease_timeout");
    assert_eq!(wait["step"], "policy_build");
    assert_eq!(wait["request_id"], terminal["request_id"]);
    assert_eq!(wait["target_id"], terminal["target_id"]);
    for row in [&wait, &terminal] {
        for field in ["pid", "child_exit_ns", "exit_code"] {
            assert!(row[field].is_null(), "{row}");
        }
    }
    let (status, extra, detail) = busy.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(extra.is_empty(), "{detail}");
    assert!(
        detail.contains("pg-policy build: cargo lease unavailable: target busy"),
        "{detail}"
    );
    let own = format!("holder pid {}", std::process::id());
    assert!(
        detail.contains(&format!(
            "PREFLIGHT_WAIT cargo target busy, cache lease held ({own}, process running for "
        )),
        "the wait names the holder and its process age: {detail}"
    );
    assert!(
        detail.contains(&format!(
            "target busy, cache lease held ({own}, process running for "
        )),
        "the refusal names the holder: {detail}"
    );
    assert!(!detail.contains("cached policy ran"), "{detail}");
    assert!(!fixture.dir.path().join("busy.children").exists());

    drop(holder);
    let (status, rows, detail) = fixture.start("reused", "", &fixture.head).finish();
    assert!(status.success() && rows.is_empty(), "{detail}");
    assert!(
        detail.contains("pg-policy: using current cached executable"),
        "{detail}"
    );
    assert!(detail.contains("cached policy ran"), "{detail}");
    assert!(!fixture.dir.path().join("reused.children").exists());
}

/// A busy target is waited for well past five seconds and the step then runs; it never fails for the wait.
#[test]
fn a_busy_target_is_waited_for_past_five_seconds_and_the_step_then_runs() {
    let mut fixture = Fixture::new();
    fixture.base.clone_from(&fixture.head);
    let artifact = fixture.cached_policy();
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    script(&artifact, "echo cached policy ran");
    let holder = cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .unwrap();
    let late = fixture.start("late", "", &fixture.head);
    late.row_within("wait", "target_busy", Duration::from_secs(4));
    std::thread::sleep(Duration::from_secs(7));
    drop(holder);
    let (status, _rows, detail) = late.finish();
    assert!(status.success(), "{detail}");
    assert!(detail.contains("PASS policy"), "{detail}");
    assert!(!detail.contains("lease_timeout"), "{detail}");
}

/// Verify compiler intervals at the actual local/lane preflight entry point.
#[test]
fn two_preflights_share_one_compiler_without_counting_waiters() {
    let fixture = Fixture::new();
    let first = fixture.start("first", "build", &fixture.head);
    let active = first.row("active", "spawned");
    assert_eq!(active["step"], "policy_build");
    assert_eq!(active["target_class"], "policy");
    assert_eq!(active["base"], fixture.base);
    assert_eq!(active["head"], fixture.head);
    assert!(active["pid"].as_u64().unwrap() > 0);
    let second = fixture.start("second", "build", &fixture.head);
    let wait = second.row("wait", "target_busy");
    assert_eq!(wait["target_id"], active["target_id"]);
    assert_ne!(wait["request_id"], active["request_id"]);
    for field in ["pid", "child_exit_ns", "exit_code"] {
        assert!(wait[field].is_null());
    }
    assert!(second
        .rows
        .recv_timeout(Duration::from_millis(125))
        .is_err());
    assert!(!fixture.dir.path().join("second.children").exists());
    fixture.release("first");
    let end = first.row("terminal", "completed");
    assert_eq!(end["request_id"], active["request_id"]);
    assert_eq!(end["pid"], active["pid"]);
    assert_eq!(end["exit_code"], 0);
    let next = second.row("active", "spawned");
    assert_eq!(next["request_id"], wait["request_id"]);
    assert!(end["child_exit_ns"].as_u64().unwrap() <= next["at_ns"].as_u64().unwrap());
    fixture.release("second");
    let end = second.row("terminal", "completed");
    assert_eq!(end["request_id"], wait["request_id"]);
    for check in [first, second] {
        let (status, rows, detail) = check.finish();
        assert!(status.success(), "{detail}");
        let compiler = match rows.as_slice() {
            [wait, active, terminal] if wait["phase"] == "wait" => {
                assert_eq!(wait["reason"], "target_busy");
                assert_eq!(wait["request_id"], active["request_id"]);
                [active, terminal]
            }
            [active, terminal] => [active, terminal],
            _ => panic!("unexpected Rust receipts: {detail}"),
        };
        assert_eq!(compiler[0]["step"], "rust");
        assert_eq!(compiler[0]["phase"], "active");
        assert_eq!(compiler[1]["reason"], "completed");
        assert_eq!(compiler[0]["request_id"], compiler[1]["request_id"]);
    }
}

/// Three checks for one target run in the order they came, whichever of the waiters polls first.
#[test]
fn waiting_checks_get_the_target_in_the_order_they_came() {
    let fixture = Fixture::new();
    let first = fixture.start("first", "build", &fixture.head);
    first.row("active", "spawned");
    let second = fixture.start("second", "build", &fixture.head);
    second.row("wait", "target_busy");
    let third = fixture.start("third", "build", &fixture.head);
    third.row("wait", "target_busy");
    fixture.release("first");
    first.row("terminal", "completed");
    second.row("active", "spawned");
    assert!(
        third.rows.recv_timeout(Duration::from_millis(400)).is_err(),
        "the later check went first"
    );
    fixture.release("second");
    second.row("terminal", "completed");
    third.row("active", "spawned");
    fixture.release("third");
    third.row("terminal", "completed");
    for check in [first, second, third] {
        let (status, _rows, detail) = check.finish();
        assert!(status.success(), "{detail}");
    }
}

/// Both a waiting and a running stale check leave the target reusable.
#[test]
fn stale_preflight_releases_admission_with_terminal_receipt() {
    let fixture = Fixture::new();
    fixture.point("running", &fixture.head);
    fixture.point("queued", &fixture.head);
    let running = fixture.start("running", "build", "running");
    let active = running.row("active", "spawned");
    let queued = fixture.start("queued", "", "queued");
    let wait = queued.row("wait", "target_busy");
    fixture.point("queued", &fixture.base);
    let end = queued.row("terminal", "stale_head");
    assert_eq!(end["request_id"], wait["request_id"]);
    assert!(end["pid"].is_null());
    let (status, rows, detail) = queued.finish();
    assert!(!status.success(), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    assert!(!fixture.dir.path().join("queued.children").exists());
    fixture.point("running", &fixture.base);
    let end = running.row("terminal", "stale_head");
    assert_eq!(end["request_id"], active["request_id"]);
    assert_eq!(end["pid"], active["pid"]);
    assert!(end["child_exit_ns"].is_u64());
    assert!(end["exit_code"].as_i64().unwrap() < 0);
    let pid = end["pid"].as_u64().unwrap();
    assert!(!Path::new("/proc").join(pid.to_string()).exists());
    let (status, rows, detail) = running.finish();
    assert!(!status.success(), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    let next = fixture.start("next", "", &fixture.head);
    let (status, rows, detail) = next.finish();
    assert!(status.success(), "{detail}");
    assert_eq!(rows[0]["target_id"], active["target_id"]);
    assert_eq!(rows[1]["reason"], "completed");
}

/// A local train test receives a staged CLI and the build uses the primary lease.
#[test]
fn test_preflight_builds_train_cli_once_before_affected_tests() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("tests/test_hooks_prepush_paths.py"), "").unwrap();
    fs::write(
        root.join("tools/checks/affected_tests.py"),
        r#"import json, os, subprocess, sys
from pathlib import Path
if "--run" in sys.argv:
    cli = Path(os.environ["PLANGRAPH_TEST_CLI"])
    assert cli.is_file() and not cli.is_relative_to(Path(os.environ["CARGO_TARGET_DIR"]))
    trace = Path(os.environ["FIXTURE_TRACE"]).read_text().splitlines()
    assert sum("--bin plangraph" in line for line in trace) == 1, trace
    raise SystemExit(subprocess.call([cli]))
print(json.dumps({"tests": ["tests/test_hooks_prepush_paths.py"]}))
"#,
    )
    .unwrap();
    let (status, rows, detail) = fixture
        .start_configured("local", "", &fixture.head, false, |command| {
            command.env("FIXTURE_TRACE", root.join("train-builds"));
        })
        .finish();
    assert!(status.success(), "{detail}");
    let train = rows
        .iter()
        .filter(|row| row["step"] == "train_cli_build")
        .collect::<Vec<_>>();
    assert_eq!(train.len(), 2, "{detail}");
    assert_eq!(train[0]["phase"], "active");
    assert_eq!(train[1]["reason"], "completed");
    assert_eq!(train[0]["request_id"], train[1]["request_id"]);
    assert_eq!(train[0]["target_id"], rows[0]["target_id"]);
}

/// A broken lock refuses Cargo and leaves independent policy checks runnable.
#[test]
fn unusable_policy_lease_reports_a_pre_spawn_refusal() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let lock = cargo_cache::lease_lock_path(&fixture.target()).unwrap();
    fs::create_dir(lock).unwrap();
    fs::write(
        root.join("tools/checks/check_changelog_docs.py"),
        "print('independent policy check ran')\n",
    )
    .unwrap();
    let run = fixture.start("broken", "", &fixture.head);
    let row = run.row("terminal", "admission_failed");
    assert_eq!(row["step"], "policy_build");
    for field in ["pid", "child_exit_ns", "exit_code"] {
        assert!(row[field].is_null(), "{row}");
    }
    let (status, rows, detail) = run.finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    assert!(
        detail.contains("pg-policy build: cargo lease unavailable"),
        "{detail}"
    );
    assert!(detail.contains("independent policy check ran"), "{detail}");
    assert!(detail.contains("policy: 1 check(s) failed:"), "{detail}");
    assert!(
        detail.lines().any(|line| line.starts_with("FAIL policy ")),
        "{detail}"
    );
    assert!(!root.join("broken.children").exists());
}
