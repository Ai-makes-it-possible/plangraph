//! An older failed job stays open until the replay runs its check on the candidate, or a verified
//! full green run covers it.
use super::*;
use std::path::Path;

const SPIKE: &str = "Rust replay spike tests";
const LINUX: &str = "Rust workspace on Linux: fmt, clippy, tests";
const WINDOWS: &str = "Rust spawner and worker core tests on Windows";

/// Every job of the hosted full tier, green.
fn full_green() -> Vec<Value> {
    let matrix = crate::land::main_gh::matrix_from_toml(crate::land::main_gh::MATRIX).unwrap();
    (100..)
        .zip(matrix.tiers["hosted"].keys())
        .map(|(id, name)| job(id, name, "success"))
        .collect()
}

/// The publisher's `ci-full` status for the first attempt of `run`.
fn witness(run: u64) -> Value {
    json!({"context":"ci-full","state":"success",
        "creator":{"id":crate::land::main_gh::ci_publisher()},
        "description":format!("run {run} attempt 1 tree {}", "d".repeat(40))})
}

/// A red shard of a narrow run and a lint failure, then one later green run.
fn red_then_green(event: &str, green: Vec<Value>) -> History {
    let mut later = tests_run(2, "success");
    later["event"] = event.into();
    let mut forge = History {
        runs: vec![later, tests_run(1, "failure")],
        ..Default::default()
    };
    forge.attempt(
        1,
        1,
        vec![
            job(10, "Rust lint: fmt and clippy", "failure"),
            job(11, "Python tests, general (shard 2 of 3)", "failure"),
        ],
    );
    forge.attempt(2, 1, green);
    forge
}

/// A full green run clears earlier reds: a dispatch by itself, a pull request run with its witness.
#[test]
fn a_verified_full_green_run_clears_earlier_reds() {
    let mut dispatch = red_then_green("workflow_dispatch", full_green());
    assert_eq!(open_jobs(&mut dispatch), []);
    let mut pull = red_then_green("pull_request", full_green());
    assert_eq!(open_jobs(&mut pull), [(1, 1, vec![10, 11])]);
    pull.statuses = vec![witness(2)];
    assert_eq!(open_jobs(&mut pull), []);
}

/// A green run that lacks one job of the full matrix, or that ran before the red, clears nothing.
#[test]
fn a_narrow_or_earlier_green_run_clears_nothing() {
    let mut narrow = full_green();
    narrow.retain(|row| row["name"] != "Rust lint: fmt and clippy");
    let mut forge = red_then_green("workflow_dispatch", narrow);
    assert_eq!(open_jobs(&mut forge), [(1, 1, vec![10, 11])]);
    let mut forge = red_then_green("workflow_dispatch", full_green());
    forge.runs[1]["run_started_at"] = "2026-01-01T03:00:00Z".into();
    assert_eq!(open_jobs(&mut forge), [(1, 1, vec![10, 11])]);
}

/// A full green rerun of the same run covers its failed earlier attempt.
#[test]
fn a_full_green_rerun_clears_its_failed_attempt() {
    let mut rerun = tests_run(1, "success");
    rerun["run_attempt"] = 2.into();
    rerun["event"] = "workflow_dispatch".into();
    let mut forge = History {
        runs: vec![rerun],
        ..Default::default()
    };
    forge.attempt(1, 1, vec![job(10, SPIKE, "failure")]);
    forge.attempt(1, 2, full_green());
    assert_eq!(open_jobs(&mut forge), []);
}

/// A run that failed before any job did stays on record until a full run is green after it.
#[test]
fn a_jobless_failure_stays_on_record() {
    let mut later = tests_run(2, "success");
    later["event"] = "workflow_dispatch".into();
    let mut forge = History {
        runs: vec![later, tests_run(1, "startup_failure")],
        ..Default::default()
    };
    forge.attempt(1, 1, Vec::new());
    forge.attempt(2, 1, vec![job(20, SPIKE, "success")]);
    assert_eq!(open_jobs(&mut forge), [(1, 1, vec![])]);
    forge.attempt(2, 1, full_green());
    assert_eq!(open_jobs(&mut forge), []);
}

/// A job without a named test blocks with its reason after a later narrow success.
#[test]
fn a_red_the_replay_cannot_run_blocks_and_says_why() {
    let mut forge = History {
        runs: vec![tests_run(2, "success"), tests_run(1, "failure")],
        ..Default::default()
    };
    forge.attempt(1, 1, vec![job(10, SPIKE, "failure")]);
    forge.attempt(2, 1, vec![job(20, SPIKE, "success")]);
    forge.logs.insert(10, "error: lint\n".into());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("receipt");
    let (slug, head) = ("fixture/example", "a".repeat(40));
    let result = record_with(&mut forge, slug, &path, "topic", &head, |gh, open| {
        replay::run_with(gh, open, directory.path(), &mut |_, _| Ok(()))
    });
    let error = result.unwrap_err();
    assert!(error.contains("has no exact replay"), "{error}");
    assert!(error.contains("only a verified full green run"), "{error}");
    assert!(!path.exists());
    assert!(require_with(&mut forge, slug, &path, "topic", &head).is_err());
}

/// A named test stands in for one failed step only, on Linux and on Windows.
#[test]
fn a_job_with_a_second_unpassed_step_gets_no_replay() {
    let mut forge = History::default();
    forge
        .logs
        .insert(10, "FAIL [ 0.1s] demo::setup one\n".into());
    let red = Red {
        failed_head: "c".repeat(40),
        run: 1,
        attempt: 1,
        jobs: vec![10],
    };
    let mut replayed = |name, seconds: &[Value]| {
        let mut row = job(10, name, "failure");
        row["steps"]
            .as_array_mut()
            .unwrap()
            .extend_from_slice(seconds);
        let open = vec![(red.clone(), vec![row])];
        replay::run_with(&mut forge, &open, Path::new("."), &mut |_, _| Ok(()))
    };
    for name in [LINUX, WINDOWS] {
        replayed(name, &[json!({"name":"Post","conclusion":"skipped"})]).unwrap();
        for second in [json!("failure"), json!("cancelled"), Value::Null] {
            let error = replayed(name, &[json!({"name":"Contract","conclusion":second})])
                .err()
                .expect("a second step must block");
            assert!(error.contains("has no exact replay"), "{error}");
        }
    }
}

/// A failure that appears while the replay runs leaves no receipt.
#[test]
fn a_history_change_during_the_replay_publishes_no_receipt() {
    let mut forge = History {
        runs: vec![tests_run(1, "failure")],
        ..Default::default()
    };
    forge.attempt(1, 1, vec![job(10, SPIKE, "failure")]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("receipt");
    let head = "a".repeat(40);
    let result = record_with(
        &mut forge,
        "fixture/example",
        &path,
        "topic",
        &head,
        |gh, _| {
            gh.runs.insert(0, tests_run(2, "failure"));
            gh.attempt(2, 1, vec![job(20, SPIKE, "failure")]);
            Ok(Vec::new())
        },
    );
    assert!(result.unwrap_err().contains("history changed"));
    assert!(!path.exists());
}
