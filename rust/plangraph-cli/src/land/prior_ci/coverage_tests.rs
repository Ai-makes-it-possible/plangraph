//! An older failed job stays open until the replay runs its check on the candidate.
use super::*;

const SPIKE: &str = "Rust replay spike tests";
const LINUX: &str = "Rust workspace on Linux: fmt, clippy, tests";
const WINDOWS: &str = "Rust spawner and worker core tests on Windows";

/// A job whose named steps all failed.
fn failed(id: u64, name: &str, steps: &[&str]) -> Value {
    let mut row = job(id, name, "failure");
    row["steps"] = steps
        .iter()
        .map(|step| json!({"name":step,"conclusion":"failure"}))
        .collect();
    row
}

/// A later run, a rerun of the same run and a full run read as nothing: no job of theirs is read.
#[test]
fn no_later_success_clears_an_earlier_red() {
    let mut rerun = tests_run(1, "success");
    rerun["run_attempt"] = 2.into();
    let mut forge = History {
        runs: vec![tests_run(2, "success"), rerun],
        ..Default::default()
    };
    forge.attempt(1, 1, vec![job(10, SPIKE, "failure")]);
    assert_eq!(open_jobs(&mut forge), [(1, 1, vec![10])]);
}

/// A run that failed before any job did stays on record after a later success.
#[test]
fn a_jobless_failure_stays_on_record() {
    let mut forge = History {
        runs: vec![tests_run(2, "success"), tests_run(1, "startup_failure")],
        ..Default::default()
    };
    forge.attempt(1, 1, Vec::new());
    assert_eq!(open_jobs(&mut forge), [(1, 1, vec![])]);
}

/// A job without a named test blocks with its reason, whatever passed later.
#[test]
fn a_red_the_replay_cannot_run_blocks_and_says_why() {
    let mut forge = History {
        runs: vec![tests_run(2, "success"), tests_run(1, "failure")],
        ..Default::default()
    };
    forge.attempt(1, 1, vec![job(10, SPIKE, "failure")]);
    forge.logs.insert(10, "error: lint\n".into());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("receipt");
    let (slug, head) = ("fixture/example", "a".repeat(40));
    let result = record_with(&mut forge, slug, &path, "topic", &head, |gh, open| {
        replay::run_with(gh, open, directory.path(), &mut |_, _| Ok(()))
    });
    let error = result.unwrap_err();
    assert!(error.contains("has no exact replay"), "{error}");
    assert!(error.contains("no later run clears it"), "{error}");
    assert!(!path.exists());
    assert!(require_with(&mut forge, slug, &path, "topic", &head).is_err());
}

/// Names from one failed step stand in for no other: Linux blocks, Windows runs each step.
#[test]
fn every_failed_step_must_run() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let workflows = root.join(".github/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    std::fs::write(
        workflows.join("tests.yml"),
        "jobs:\n  rust-windows:\n    steps:\n      - name: Unit\n        run: cargo test -p demo\n      - name: Contract\n        run: cargo test -p demo --test setup\n",
    )
    .unwrap();
    super::super::git::out(root, &["init", "--quiet"]).unwrap();
    super::super::git::out(root, &["add", ".github"]).unwrap();
    let tree = super::super::git::out(root, &["write-tree"]).unwrap();
    let mut forge = History::default();
    forge
        .logs
        .insert(10, "FAIL [ 0.1s] demo::setup one\n".into());
    let red = Red {
        failed_head: tree,
        run: 1,
        attempt: 1,
        jobs: vec![10],
    };
    let mut ran = Vec::new();
    let mut replayed = |name| {
        let open = vec![(red.clone(), vec![failed(10, name, &["Unit", "Contract"])])];
        replay::run_with(&mut forge, &open, root, &mut |_, checks| {
            ran.extend(checks);
            Ok(())
        })
        .map(|_| ())
    };
    assert!(replayed(LINUX).unwrap_err().contains("has no exact replay"));
    replayed(WINDOWS).unwrap();
    let cargo = |args: &str| replay::Check::Cargo(args.split(' ').map(str::to_owned).collect());
    assert_eq!(
        ran,
        [
            cargo("cargo test -p demo"),
            cargo("cargo test -p demo --test setup")
        ]
    );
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
