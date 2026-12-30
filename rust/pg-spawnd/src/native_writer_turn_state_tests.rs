use super::{retry::*, retry_tests::turn_result, turn_result::*};
use serde_json::json;
use std::{fs, io::Write, os::unix::process::ExitStatusExt, path::Path, process::ExitStatus};

const RUN: &str = "run-fixture";
const SESSION: &str = "01234567-89ab-4cde-8f01-0123456789ab";
const OTHER_SESSION: &str = "98765432-10ab-4cde-8f01-0123456789ab";
const PROVIDER: &str = "You've hit your usage limit. Try again at Jan 1st, 2099 8:24 PM.";

struct FixtureRetry(Retry, pg_worker_core::lockfile::LockGuard);
impl FixtureRetry {
    fn open(run: &Path, id: &str, recover: bool, now: i64) -> Result<Self, String> {
        let retry = Retry::read(run, id, recover, now)?;
        let mut command = std::process::Command::new("fixture");
        command.arg("sandbox_workspace_write.writable_roots=[]");
        let lock = retry.lock(&command, run)?;
        Ok(Self(retry, lock))
    }
    fn arm(self, verify: impl FnOnce() -> Result<Binding, String>) -> Result<Armed, String> {
        self.0.arm(self.1, verify, || Ok(()))
    }
}

impl std::ops::Deref for FixtureRetry {
    type Target = Retry;
    fn deref(&self) -> &Retry {
        &self.0
    }
}

fn log(session: &str, message: &str) -> String {
    format!(
        "{}\n{}\n{}\n{}\n",
        json!({"type":"thread.started", "thread_id":session}),
        json!({"type":"turn.started"}),
        json!({"type":"item.completed", "item":{"type":"command_execution","exit_code":0}}),
        json!({"type":"turn.failed", "error":{"message":message}}),
    )
}

fn failure(log: &str, status: i32, session: Option<&str>) -> Failure {
    turn_result(log.as_bytes(), ExitStatus::from_raw(status), session).unwrap_err()
}

#[test]
fn native_writer_turn_retry_requires_a_proven_incomplete_turn() {
    let canonical = log(SESSION, PROVIDER);
    let Failure::Quota {
        limit,
        interruption: Some(stop),
    } = failure(&canonical, 256, None)
    else {
        panic!("expected an identified terminal allowance stop");
    };
    assert_eq!(stop.session, SESSION);
    assert_eq!(Some(stop.retry_at), limit.reset_epoch);
    assert!(matches!(failure(&canonical, 9, None), Failure::Other(_)));
    assert!(matches!(
        failure(&canonical, 256, Some(OTHER_SESSION)),
        Failure::Other(_)
    ));
    assert!(matches!(
        failure(
            &(canonical.clone() + "{\"type\":\"turn.completed\"}\n"),
            256,
            None
        ),
        Failure::Other(_)
    ));
    let conflicting =
        canonical + "{\"type\":\"turn.failed\",\"error\":{\"message\":\"unrelated\"}}\n";
    assert!(matches!(
        failure(&conflicting, 256, None),
        Failure::Other(_)
    ));
    for input in [
        log(SESSION, "You've hit your usage limit."),
        log("--invalid-session", PROVIDER),
        log(SESSION, PROVIDER).replace("{\"type\":\"turn.started\"}\n", ""),
    ] {
        assert!(matches!(
            failure(&input, 256, None),
            Failure::Quota {
                interruption: None,
                ..
            }
        ));
    }
    let quoted = json!({"type":"item.completed", "item":{"type":"agent_message", "text":PROVIDER}});
    for message in [quoted.to_string(), format!("fixture refusal: {PROVIDER}")] {
        assert!(matches!(failure(&message, 256, None), Failure::Other(_)));
    }
}

#[test]
fn native_writer_reset_uses_the_report_time_across_midnight_and_new_year() {
    use chrono::{Local, TimeZone};
    let before = Local
        .with_ymd_and_hms(2025, 12, 31, 23, 55, 0)
        .single()
        .unwrap();
    let reset = Local
        .with_ymd_and_hms(2026, 1, 1, 0, 5, 0)
        .single()
        .unwrap();
    for stamp in ["12:05 AM", "Jan 1st, 12:05 AM"] {
        let output = log(
            SESSION,
            &format!("You've hit your usage limit. Try again at {stamp}."),
        );
        let result = turn_result_at(
            output.as_bytes(),
            ExitStatus::from_raw(256),
            None,
            Some(|_| before.timestamp()),
        );
        let Err(Failure::Quota {
            interruption: Some(stop),
            ..
        }) = result
        else {
            panic!("{result:?}");
        };
        assert_eq!(stop.retry_at, reset.timestamp());
    }
}

#[test]
fn native_writer_rejects_a_writable_retry_root_before_opening_the_lock() {
    let dir = super::tests::retry_fixture_dir();
    let run = seed(dir.path());
    let retry = Retry::read(&run, RUN, false, 1).unwrap();
    let mut command = std::process::Command::new("fixture");
    command.arg("sandbox_workspace_write.writable_roots=[]");
    assert!(retry.lock(&command, dir.path()).is_err());
    assert!(!dir.path().join("writer-retries").exists());
}

pub(super) fn binding() -> Binding {
    Binding {
        write: WriteIdentity {
            run_id: RUN.into(),
            model: super::super::WRITER_MODEL.into(),
            claim: "1".repeat(64),
            selection: "2".repeat(64),
            checkpoint: "3".repeat(64),
        },
        worktree: "4".repeat(64),
    }
}

fn seed(root: &Path) -> std::path::PathBuf {
    let run = root.join("runs").join(RUN);
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("record.json"), "existing run checkpoint").unwrap();
    fs::write(run.join("worktree.patch"), "partial work").unwrap();
    run
}

#[test]
fn native_writer_turn_retry_ignores_quota_text_planted_in_the_run_log() {
    let dir = super::tests::retry_fixture_dir();
    let run = seed(dir.path());
    let mut public = fs::OpenOptions::new()
        .create_new(true)
        .append(true)
        .open(run.join("native.log"))
        .unwrap();
    public.write_all(log(SESSION, PROVIDER).as_bytes()).unwrap();
    let retry = FixtureRetry::open(&run, RUN, false, 1).unwrap();
    let mut capture = retry.capture().unwrap();
    let ordinary = log(SESSION, "fixture refusal");
    capture
        .writer()
        .unwrap()
        .write_all(ordinary.as_bytes())
        .unwrap();
    capture.mirror(&mut public).unwrap();
    assert!(matches!(
        capture.result(ExitStatus::from_raw(256), None),
        Err(Failure::Other(_))
    ));
    assert!(fs::read_to_string(run.join("native.log"))
        .unwrap()
        .ends_with(&ordinary));
}

fn park(run: &Path) -> (Binding, i64) {
    let output = log(SESSION, PROVIDER);
    fs::write(run.join("native.log"), &output).unwrap();
    let Failure::Quota {
        interruption: Some(stop),
        ..
    } = failure(&output, 256, None)
    else {
        panic!("expected a parkable interruption");
    };
    let before = binding();
    let retry = FixtureRetry::open(run, RUN, false, stop.retry_at - 1).unwrap();
    let capture = retry.capture().unwrap();
    capture
        .writer()
        .unwrap()
        .write_all(output.as_bytes())
        .unwrap();
    let reserved = retry.arm(|| Ok(before.clone())).unwrap();
    let mut after = before;
    after.worktree = "5".repeat(64);
    assert!(reserved
        .park(|| Ok(after.clone()), stop.session, stop.retry_at, capture)
        .unwrap());
    (after, stop.retry_at)
}

#[test]
fn native_writer_turn_retry_survives_restart_and_leaves_work_in_place() {
    let dir = super::tests::retry_fixture_dir();
    let run = seed(dir.path());
    let (binding, reset) = park(&run);
    let state = dir
        .path()
        .join("writer-retries")
        .join(format!("{RUN}.writer-turn-v1.json"));
    let parked = fs::read(&state).unwrap();
    assert!(FixtureRetry::open(&run, RUN, true, reset - 1).is_err());
    assert!(FixtureRetry::open(&run, RUN, false, reset).is_err());
    assert_eq!(fs::read(&state).unwrap(), parked);
    let recovery = FixtureRetry::open(&run, RUN, true, reset).unwrap();
    assert_eq!(recovery.session(), Some(SESSION));
    let capture = recovery.capture().unwrap();
    let reserved = recovery.arm(|| Ok(binding)).unwrap();
    assert!(!reserved
        .park(
            || panic!("cannot re-park"),
            SESSION.into(),
            reset + 10,
            capture
        )
        .unwrap());
    assert!(FixtureRetry::open(&run, RUN, true, reset + 10).is_err());
    assert!(FixtureRetry::open(&run, RUN, false, reset + 10).is_err());
    assert_eq!(
        fs::read_to_string(run.join("record.json")).unwrap(),
        "existing run checkpoint"
    );
    assert_eq!(
        fs::read_to_string(run.join("worktree.patch")).unwrap(),
        "partial work"
    );
    assert_eq!(
        fs::read_to_string(run.join("native.log")).unwrap(),
        log(SESSION, PROVIDER)
    );
    assert_eq!(
        fs::read_to_string(state.with_extension("log")).unwrap(),
        log(SESSION, PROVIDER)
    );
}

#[test]
fn native_writer_turn_retry_two_contenders_cannot_both_launch() {
    let dir = super::tests::retry_fixture_dir();
    let run = seed(dir.path());
    let (binding, reset) = park(&run);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let try_launch = || {
            barrier.wait();
            FixtureRetry::open(&run, RUN, true, reset)
                .and_then(|retry| retry.arm(|| Ok(binding.clone())))
                .is_ok()
        };
        let contenders = [scope.spawn(try_launch), scope.spawn(try_launch)];
        assert_eq!(
            contenders
                .map(|thread| thread.join().unwrap())
                .into_iter()
                .filter(|won| *won)
                .count(),
            1
        );
    });
    assert!(FixtureRetry::open(&run, RUN, true, reset + 1).is_err());
}

#[test]
fn native_writer_turn_retry_refuses_stale_missing_or_changed_inputs() {
    let dir = super::tests::retry_fixture_dir();
    let run = seed(dir.path());
    let (binding, reset) = park(&run);
    for reason in ["original claim is missing", "original claim is stale"] {
        assert!(FixtureRetry::open(&run, RUN, true, reset)
            .unwrap()
            .arm(|| Err(reason.into()))
            .is_err());
    }
    let fields: [fn(&mut Binding) -> &mut String; 5] = [
        |binding| &mut binding.write.claim,
        |binding| &mut binding.write.selection,
        |binding| &mut binding.write.checkpoint,
        |binding| &mut binding.worktree,
        |binding| &mut binding.write.model,
    ];
    for field in fields {
        let mut changed = binding.clone();
        *field(&mut changed) = "a".repeat(64);
        assert!(FixtureRetry::open(&run, RUN, true, reset)
            .unwrap()
            .arm(|| Ok(changed))
            .is_err());
    }
    assert!(FixtureRetry::open(&run, RUN, true, reset)
        .unwrap()
        .arm(|| Ok(binding))
        .is_ok());
}

#[test]
fn native_writer_turn_retry_refuses_uncertain_or_invalid_state() {
    let dir = super::tests::retry_fixture_dir();
    let run = seed(dir.path());
    assert!(FixtureRetry::open(&run, RUN, true, 10).is_err());
    drop(
        FixtureRetry::open(&run, RUN, false, 10)
            .unwrap()
            .arm(|| Ok(binding()))
            .unwrap(),
    );
    assert!(FixtureRetry::open(&run, RUN, false, 10).is_err());
    assert!(FixtureRetry::open(&run, RUN, true, 10).is_err());
    let state = dir
        .path()
        .join("writer-retries")
        .join(format!("{RUN}.writer-turn-v1.json"));
    fs::write(&state, "bad record").unwrap();
    assert!(FixtureRetry::open(&run, RUN, false, 10).is_err());
    assert!(FixtureRetry::open(&run, RUN, true, 10).is_err());
    let dir = super::tests::retry_fixture_dir();
    let run = seed(dir.path());
    let (_, reset) = park(&run);
    fs::write(
        dir.path()
            .join("writer-retries")
            .join(format!("{RUN}.writer-turn-v1.log")),
        "short",
    )
    .unwrap();
    assert!(FixtureRetry::open(&run, RUN, true, reset).is_err());
}

#[test]
fn native_writer_rejected_claim_leaves_receipts_and_keeps_park_failure_capture() {
    let dir = super::tests::retry_fixture_dir();
    let run = seed(dir.path());
    let receipt = run.join("receipt");
    fs::write(&receipt, "earlier turn").unwrap();
    let retry = FixtureRetry::open(&run, RUN, false, 1).unwrap();
    let failed = retry.0.arm(
        retry.1,
        || Err("stale claim".into()),
        || fs::remove_file(&receipt).map_err(|error| error.to_string()),
    );
    assert!(failed.is_err());
    assert!(receipt.is_file());
    let retry = FixtureRetry::open(&run, RUN, false, 1).unwrap();
    let capture = retry.capture().unwrap();
    capture
        .writer()
        .unwrap()
        .write_all(b"private evidence")
        .unwrap();
    let reserved = retry.arm(|| Ok(binding())).unwrap();
    let error = reserved
        .park(|| Err("expired claim".into()), SESSION.into(), 10, capture)
        .unwrap_err();
    assert!(error.contains("expired claim"));
    assert!(fs::read_dir(dir.path().join("writer-retries"))
        .unwrap()
        .flatten()
        .any(|entry| {
            fs::read(entry.path()).is_ok_and(|contents| contents == b"private evidence")
        }));
}
