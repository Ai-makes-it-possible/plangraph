use super::{retry::*, turn_result::*};
use serde_json::json;
use std::{fs, io::Write, os::unix::process::ExitStatusExt, path::Path, process::ExitStatus};

const RUN: &str = "run-fixture";
const SESSION: &str = "01234567-89ab-4cde-8f01-0123456789ab";
const OTHER_SESSION: &str = "98765432-10ab-4cde-8f01-0123456789ab";
const PROVIDER: &str = "You've hit your usage limit. Try again at Jan 1st, 2099 8:24 PM.";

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

fn binding() -> Binding {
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
    let run = root.join(RUN);
    fs::create_dir(&run).unwrap();
    fs::write(run.join("record.json"), "existing run checkpoint").unwrap();
    fs::write(run.join("worktree.patch"), "partial work").unwrap();
    run
}

#[test]
fn native_writer_turn_retry_ignores_quota_text_planted_in_the_run_log() {
    let dir = tempfile::tempdir().unwrap();
    let run = seed(dir.path());
    let mut public = fs::OpenOptions::new()
        .create_new(true)
        .append(true)
        .open(run.join("native.log"))
        .unwrap();
    public.write_all(log(SESSION, PROVIDER).as_bytes()).unwrap();
    let retry = Retry::open(&run, RUN, false, 1).unwrap();
    let mut capture = retry.capture().unwrap();
    let ordinary = log(SESSION, "fixture refusal");
    capture
        .writer()
        .unwrap()
        .write_all(ordinary.as_bytes())
        .unwrap();
    capture.mirror(&mut public).unwrap();
    assert!(matches!(
        turn_result(capture.reader().unwrap(), ExitStatus::from_raw(256), None),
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
    let retry = Retry::open(run, RUN, false, stop.retry_at - 1).unwrap();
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
    let dir = tempfile::tempdir().unwrap();
    let run = seed(dir.path());
    let (binding, reset) = park(&run);
    let state = dir.path().join(format!("{RUN}.writer-turn-v1.json"));
    let parked = fs::read(&state).unwrap();
    assert!(Retry::open(&run, RUN, true, reset - 1).is_err());
    assert!(Retry::open(&run, RUN, false, reset).is_err());
    assert_eq!(fs::read(&state).unwrap(), parked);
    let recovery = Retry::open(&run, RUN, true, reset).unwrap();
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
    assert!(Retry::open(&run, RUN, true, reset + 10).is_err());
    assert!(Retry::open(&run, RUN, false, reset + 10).is_err());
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
    let dir = tempfile::tempdir().unwrap();
    let run = seed(dir.path());
    let (binding, reset) = park(&run);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let try_launch = || {
            barrier.wait();
            Retry::open(&run, RUN, true, reset)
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
    assert!(Retry::open(&run, RUN, true, reset + 1).is_err());
}

#[test]
fn native_writer_turn_retry_refuses_stale_missing_or_changed_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let run = seed(dir.path());
    let (binding, reset) = park(&run);
    for reason in ["original claim is missing", "original claim is stale"] {
        assert!(Retry::open(&run, RUN, true, reset)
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
        assert!(Retry::open(&run, RUN, true, reset)
            .unwrap()
            .arm(|| Ok(changed))
            .is_err());
    }
    assert!(Retry::open(&run, RUN, true, reset)
        .unwrap()
        .arm(|| Ok(binding))
        .is_ok());
}

#[test]
fn native_writer_turn_retry_refuses_uncertain_or_invalid_state() {
    let dir = tempfile::tempdir().unwrap();
    let run = seed(dir.path());
    assert!(Retry::open(&run, RUN, true, 10).is_err());
    drop(
        Retry::open(&run, RUN, false, 10)
            .unwrap()
            .arm(|| Ok(binding()))
            .unwrap(),
    );
    assert!(Retry::open(&run, RUN, false, 10).is_err());
    assert!(Retry::open(&run, RUN, true, 10).is_err());
    let state = dir.path().join(format!("{RUN}.writer-turn-v1.json"));
    fs::write(&state, "bad record").unwrap();
    assert!(Retry::open(&run, RUN, false, 10).is_err());
    assert!(Retry::open(&run, RUN, true, 10).is_err());
    let dir = tempfile::tempdir().unwrap();
    let run = seed(dir.path());
    let (_, reset) = park(&run);
    fs::write(
        dir.path().join(format!("{RUN}.writer-turn-v1.log")),
        "short",
    )
    .unwrap();
    assert!(Retry::open(&run, RUN, true, reset).is_err());
}
