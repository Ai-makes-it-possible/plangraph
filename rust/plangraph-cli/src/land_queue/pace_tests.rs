//! Pacing: two merge runs while green heads wait, a third beside a run that has its jobs placed,
//! and an order file that only sorts.
use super::tests::fixture::{forge::MergeRun, refusals, Fixture};
use serde_json::{json, Value};
use std::fs;

fn fit(fixture: &mut Fixture, number: u64) {
    let head = fixture.pull(number, &[(&format!("src/{number}.txt"), "text\n")]);
    fixture.review(&head, "openai", "VERDICT: PASS\n");
}

fn fits(numbers: std::ops::RangeInclusive<u64>) -> Fixture {
    let mut fixture = Fixture::new();
    for number in numbers {
        fit(&mut fixture, number);
    }
    fixture
}

fn unreadable(record: &Value) -> &Value {
    &record["unreadable"]
}

#[test]
fn two_entries_fill_at_once_and_a_third_needs_a_run() {
    let mut fixture = fits(1..=4);
    let record = fixture.run(true).unwrap();
    assert_eq!(fixture.asked(), [1, 2], "{record}");
    for number in [3, 4] {
        assert_eq!(refusals(&record, number), ["pace"], "{record}");
    }
}

/// The run of the queued pull request 1 while 3 waits behind 1 and 2.
fn third(run: Option<MergeRun>) -> (Vec<u64>, Value) {
    let mut fixture = fits(1..=4);
    fixture.forge.queue = vec![1, 2];
    fixture.forge.runs.extend(run.map(|run| (1, run)));
    let record = fixture.run(true).unwrap();
    (fixture.asked(), record)
}

#[test]
fn a_third_waits_until_a_run_has_its_jobs_placed_and_fewer_than_ten_left() {
    let mut other = MergeRun::placed(0);
    (other.path, other.status) = (".github/workflows/release.yml", "completed");
    let not_placed = [
        ("not built yet", None),
        ("built, but no test run is listed", Some(other)),
        (
            "a job waits for a runner",
            Some(MergeRun::placed(3).with("late", "queued")),
        ),
        ("ten jobs left", Some(MergeRun::placed(10))),
        (
            "the build others wait for runs",
            Some(
                MergeRun::placed(2)
                    .with("Rust workspace on Linux: fmt, clippy, tests", "in_progress"),
            ),
        ),
        (
            "nothing is left but the run goes on",
            Some(MergeRun::placed(0)),
        ),
        (
            "the selection still runs",
            Some(MergeRun {
                jobs: vec![("Select suites for this change".into(), "in_progress")],
                ..MergeRun::placed(0)
            }),
        ),
    ];
    for (case, run) in not_placed {
        let (asked, record) = third(run);
        assert!(asked.is_empty(), "{case}: {record}");
        assert_eq!(refusals(&record, 3), ["pace"], "{case}: {record}");
    }
    let mut ended = MergeRun::placed(0);
    ended.status = "completed";
    for (case, run) in [("nine jobs left", MergeRun::placed(9)), ("ended", ended)] {
        let (asked, record) = third(Some(run));
        assert_eq!(asked, [3], "{case}: {record}");
        assert_eq!(refusals(&record, 4), ["queue-full"], "{case}: {record}");
    }
}

#[test]
fn unreadable_merge_runs_admit_no_third_and_are_named() {
    let mut fixture = fits(1..=3);
    fixture.forge.queue = vec![1, 2];
    fixture.forge.runs.insert(1, MergeRun::placed(1));
    fixture.forge.broken = Some("merge-runs");
    let record = fixture.run(true).unwrap();
    assert!(fixture.asked().is_empty(), "{record}");
    assert_eq!(refusals(&record, 3), ["pace"], "{record}");
    assert_eq!(unreadable(&record), &json!(["merge-runs"]));

    // With one entry the second needs no run.
    fixture.forge.queue = vec![1];
    let record = fixture.run(true).unwrap();
    assert_eq!(fixture.asked(), [2], "{record}");
    assert_eq!(unreadable(&record), &json!(["merge-runs"]));
}

#[test]
fn an_order_file_sorts_the_candidates_and_holds_nothing_back() {
    let mut fixture = fits(1..=3);
    fixture.forge.pulls[1]["headRefName"] = json!("codex/batch-second");
    let config = fixture.home().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let file = config.join("land-queue.order");
    // 99 is no open pull request: nothing waits for it.
    fs::write(&file, "# first\n99\n3\n\ncodex/batch-second  # then this\n").unwrap();
    let record = fixture.run(true).unwrap();
    assert_eq!(fixture.asked(), [3, 2], "{record}");

    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let record = fixture.run(true).unwrap();
    assert_eq!(unreadable(&record), &json!(["order-file"]), "{record}");
    assert_eq!(fixture.asked(), [3, 2], "{record}");
}

/// The jobs other jobs wait for are the ones the workflow says they are.
#[test]
fn the_feeding_jobs_match_the_test_workflow() {
    let workflow = include_str!("../../../../.github/workflows/tests.yml");
    let mut names = std::collections::BTreeMap::new();
    let mut waited = std::collections::BTreeSet::new();
    let mut job = "";
    for line in workflow.split_once("\njobs:\n").unwrap().1.lines() {
        if let Some(id) = line
            .strip_prefix("  ")
            .filter(|rest| !rest.starts_with(' '))
        {
            job = id.trim_end_matches(':');
        } else if let Some(name) = line.strip_prefix("    name: ") {
            names.insert(job, name.trim_matches(['\'', '"']));
        } else if let Some(needs) = line.strip_prefix("    needs: ") {
            // The gate waits for all of them and is itself the last job.
            if job != "ci-gate" {
                waited.extend(
                    needs
                        .trim_matches(['[', ']'])
                        .split(',')
                        .map(|need| need.trim().to_owned()),
                );
            }
        }
    }
    let waited: std::collections::BTreeSet<_> =
        waited.iter().map(|id| names[id.as_str()]).collect();
    assert_eq!(waited, super::pace::FEEDS.into_iter().collect());
}
