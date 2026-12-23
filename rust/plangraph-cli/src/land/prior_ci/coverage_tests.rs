//! Which later attempts prove an older failed job fixed.
use super::*;

const SHARD: &str = "Python tests, general (shard 1 of 4)";
const SPIKE: &str = "Rust replay spike tests";
const FULL: &str = "Rust workspace tests (shard 1 of 3)";

/// A job narrowed by affected mode closes only in its own run's rerun or a full run, a whole-tree
/// job in any later success, and a skipped or absent job never.
#[test]
fn partial_rerun_settles_only_proved_jobs() {
    let mut rerun = tests_run(8, "success");
    rerun["run_attempt"] = 2.into();
    let mut forge = History {
        runs: vec![tests_run(9, "success"), rerun, tests_run(7, "failure")],
        ..Default::default()
    };
    let (gate, size) = ("ci-gate", "File size limit (400 lines)");
    let mut later = vec![
        job(90, gate, "success"),
        job(91, size, "success"),
        job(92, SHARD, "success"),
        job(93, SPIKE, "skipped"),
    ];
    forge.attempt(9, 1, later.clone());
    forge.attempt(
        8,
        2,
        vec![job(83, gate, "success"), job(84, SPIKE, "success")],
    );
    forge.attempt(
        8,
        1,
        vec![
            job(80, gate, "failure"),
            job(81, SPIKE, "failure"),
            job(82, SHARD, "failure"),
        ],
    );
    forge.attempt(
        7,
        1,
        vec![
            job(70, size, "failure"),
            job(71, SHARD, "failure"),
            job(72, SPIKE, "failure"),
        ],
    );
    assert_eq!(
        open_jobs(&mut forge),
        [(8, 1, vec![82]), (7, 1, vec![71, 72])]
    );

    later.push(job(94, FULL, "success"));
    forge.attempt(9, 1, later.clone());
    assert_eq!(open_jobs(&mut forge), [(7, 1, vec![72])]);

    later[3] = job(93, SPIKE, "success");
    forge.attempt(9, 1, later);
    assert_eq!(open_jobs(&mut forge), []);
}

/// A rerun that fails after another run passed stays open: start times order attempts across runs.
#[test]
fn a_later_rerun_failure_outlives_an_earlier_success_of_another_run() {
    let mut rerun = tests_run(1, "failure");
    rerun["run_attempt"] = 2.into();
    rerun["run_started_at"] = started(3, 0).into();
    let mut forge = History {
        runs: vec![tests_run(2, "success"), rerun],
        ..Default::default()
    };
    forge.attempt(
        2,
        1,
        vec![job(20, FULL, "success"), job(21, SHARD, "success")],
    );
    forge.attempt(1, 1, vec![job(11, SHARD, "failure")]);
    forge.attempt(1, 2, vec![job(12, SHARD, "failure")]);
    assert_eq!(open_jobs(&mut forge), [(1, 2, vec![12])]);
    forge.runs[1]["run_started_at"] = Value::Null;
    let error = unresolved(&mut forge, "fixture/example", "topic").err();
    assert!(error.unwrap().contains("no start time"));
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

/// A run that failed before any job did is closed by a later success, but not by an older one.
#[test]
fn jobless_failure_counts_only_without_a_later_success() {
    let mut forge = History {
        runs: vec![tests_run(2, "success"), tests_run(1, "startup_failure")],
        ..Default::default()
    };
    forge.attempt(1, 1, Vec::new());
    assert_eq!(open_jobs(&mut forge), []);
    forge.runs[1]["run_started_at"] = started(3, 0).into();
    assert_eq!(open_jobs(&mut forge), [(1, 1, vec![])]);
}

/// The full-run proof rests on the workflow running the shards under the full selection only.
#[test]
fn the_workspace_shards_run_only_under_the_full_selection() {
    let workflow = include_str!("../../../../../.github/workflows/tests.yml").replace('\r', "");
    assert!(workflow.contains(concat!(
        "name: \"Rust workspace tests (shard ${{ matrix.shard }} of 3)\"\n",
        "    needs: [select, rust]\n",
        "    if: needs.select.outputs.rust == 'true' && needs.select.outputs.affected != 'true'\n",
    )));
}
