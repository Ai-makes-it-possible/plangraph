//! Recorded GitHub answers for merge runs whose queue branch is gone.
use super::cancel_gone;
use crate::ci_watch::github::{deadline, Github};
use serde_json::{json, Value};
use std::{collections::VecDeque, fs, path::Path, time::Duration};

const BRANCH: &str = "gh-readonly-queue/main/pr-1656-head";
const NOW: i64 = 1_798_016_400; // 2026-12-23T09:00:00Z

/// What GitHub answers during one reading.
#[derive(Clone, Default)]
struct Reading {
    runs: Vec<Value>,
    branches: Vec<&'static str>,
    queued: Vec<&'static str>,
    broken: Option<&'static str>,
}

#[derive(Default)]
struct Forge {
    readings: VecDeque<Reading>,
    now: Reading,
    cancelled: Vec<u64>,
    /// The error every cancel returns.
    fails: Option<&'static str>,
    /// GitHub takes the cancel although its reply does not arrive.
    lost: bool,
    /// Where the receipts must already name a run when its cancel is sent.
    ledger: Option<std::path::PathBuf>,
}

impl Forge {
    /// Answer the given readings in turn.
    fn new(readings: &[Reading]) -> Self {
        Self {
            readings: readings.iter().cloned().collect(),
            ..Self::default()
        }
    }
    /// Fail the named request of this reading.
    fn check(&self, request: &str) -> Result<(), String> {
        match self.now.broken {
            Some(broken) if broken == request => Err("API rate limit exceeded".into()),
            _ => Ok(()),
        }
    }
}

impl Github for Forge {
    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        assert!(deadline().is_some(), "a request without a time limit");
        if let Some(query) = endpoint.strip_prefix("actions/runs?event=merge_group&status=") {
            let status = query.split('&').next().unwrap();
            if status == "queued" {
                self.now = self.readings.pop_front().expect("an unexpected reading");
            }
            self.check("runs")?;
            assert_eq!(field, Some("workflow_runs"));
            return Ok(self
                .now
                .runs
                .iter()
                .filter(|run| run["status"] == status)
                .cloned()
                .collect());
        }
        assert_eq!(endpoint, "git/matching-refs/heads/gh-readonly-queue/main/");
        self.check("refs")?;
        Ok(self
            .now
            .branches
            .iter()
            .map(|branch| json!({"ref": format!("refs/heads/{branch}")}))
            .collect())
    }
    fn graphql(&mut self, query: &str, _variables: &[(&str, &str)]) -> Result<Value, String> {
        assert!(deadline().is_some(), "a request without a time limit");
        assert!(query.contains("headCommit{oid}"), "{query}");
        self.check("queue")?;
        let nodes: Vec<_> = self
            .now
            .queued
            .iter()
            .map(|oid| json!({"headCommit":{"oid":oid}}))
            .chain([json!({"headCommit":null})])
            .collect();
        Ok(json!({"data":{"repository":{"mergeQueue":{"entries":{
            "pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":nodes}}}}}))
    }
    fn page(&mut self, endpoint: &str, _field: Option<&str>) -> Result<Vec<Value>, String> {
        panic!("unexpected request {endpoint}")
    }
    fn log(&mut self, _job: u64) -> Result<String, String> {
        panic!("no log is read")
    }
    fn rerun(&mut self, _run: u64) -> Result<(), String> {
        panic!("nothing is rerun")
    }
    fn run_verb(&mut self, run: u64, verb: &str) -> Result<(), String> {
        assert_eq!(verb, "cancel");
        assert!(deadline().is_some(), "a request without a time limit");
        if let Some(path) = &self.ledger {
            let receipts = fs::read_to_string(path).unwrap();
            assert!(receipts.contains(&run.to_string()), "{receipts}");
        }
        if let Some(error) = self.fails {
            return Err(error.into());
        }
        self.cancelled.push(run);
        if self.lost {
            return Err("unknown outcome: gh time limit reached".into());
        }
        Ok(())
    }
}

/// A run as the run list reports it.
fn run(status: &str, event: &str, branch: &str) -> Value {
    json!({"id":51273419333_u64, "status":status, "event":event, "head_branch":branch,
        "head_sha":"c1", "created_at":"2026-12-23T07:20:00Z"})
}

/// A reading with one running merge run and neither its branch nor a queue entry.
fn gone() -> Reading {
    Reading {
        runs: vec![run("in_progress", "merge_group", BRANCH)],
        branches: vec!["gh-readonly-queue/main/pr-9-new"],
        queued: vec!["c2"],
        broken: None,
    }
}

/// One pass, returning its lines and the waits between its readings.
fn pass(forge: &mut Forge, dir: &Path, dry: bool) -> (Vec<String>, Vec<Duration>) {
    pass_at(forge, "o/r", dir, dry, NOW)
}

/// One pass of one repository at one time.
fn pass_at(
    forge: &mut Forge,
    repo: &str,
    dir: &Path,
    dry: bool,
    now: i64,
) -> (Vec<String>, Vec<Duration>) {
    let mut waits = Vec::new();
    let rows = cancel_gone(forge, repo, dir, dry, now, |time| waits.push(time));
    assert_eq!(deadline(), None, "the time limit outlived the pass");
    (rows, waits)
}

#[test]
fn queue_run_gone_on_two_readings_is_cancelled_once() {
    for status in ["queued", "in_progress"] {
        let root = tempfile::tempdir().unwrap();
        let mut reading = gone();
        reading.runs[0]["status"] = json!(status);
        let mut forge = Forge::new(&[reading.clone(), reading.clone(), reading]);
        let (rows, waits) = pass(&mut forge, root.path(), false);
        assert_eq!(forge.cancelled, [51273419333]);
        assert_eq!(
            rows,
            [
                "cancelled merge run 51273419333 of pull request #1656 after 100 min: \
              its queue branch and queue entry are gone"
            ]
        );
        assert!(waits.len() == 1 && waits[0] >= Duration::from_secs(60));
        // GitHub still lists the run while it stops.
        let (rows, waits) = pass(&mut forge, root.path(), false);
        assert_eq!((rows, waits), (Vec::new(), Vec::new()));
        assert_eq!(forge.cancelled, [51273419333]);
    }
}

#[test]
fn queue_run_with_a_branch_an_entry_or_another_event_is_left_alone() {
    let mut living = gone();
    living.branches = vec![BRANCH];
    let mut entry = gone();
    entry.queued = vec!["c1"];
    let mut push = gone();
    push.runs = vec![run("in_progress", "push", BRANCH)];
    let mut pull = gone();
    pull.runs = vec![run("in_progress", "merge_group", "codex/batch-x")];
    let mut done = gone();
    done.runs = vec![run("completed", "merge_group", BRANCH)];
    for reading in [living, entry, push, pull, done] {
        let root = tempfile::tempdir().unwrap();
        let mut forge = Forge::new(&[reading]);
        let (rows, waits) = pass(&mut forge, root.path(), false);
        assert_eq!((rows, waits), (Vec::new(), Vec::new()));
        assert!(forge.cancelled.is_empty());
    }
}

#[test]
fn queue_run_gone_only_once_is_left_alone() {
    let mut back = gone();
    back.branches = vec![BRANCH];
    let mut named = gone();
    named.queued = vec!["c1"];
    let mut ended = gone();
    ended.runs.clear();
    for second in [back, named, ended] {
        let root = tempfile::tempdir().unwrap();
        let mut forge = Forge::new(&[gone(), second]);
        assert_eq!(pass(&mut forge, root.path(), false).0, Vec::<String>::new());
        assert!(forge.cancelled.is_empty());
    }
}

#[test]
fn queue_run_failed_reading_changes_nothing() {
    for request in ["runs", "refs", "queue"] {
        let mut broken = gone();
        broken.broken = Some(request);
        for readings in [vec![broken.clone()], vec![gone(), broken]] {
            let root = tempfile::tempdir().unwrap();
            let mut forge = Forge::new(&readings);
            let (rows, _) = pass(&mut forge, root.path(), false);
            assert!(forge.cancelled.is_empty(), "{request}");
            assert!(
                rows.len() == 1 && rows[0].starts_with("merge runs left alone: "),
                "{rows:?}"
            );
        }
    }
}

#[test]
fn queue_run_dry_run_only_names_the_run() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    let mut forge = Forge::new(&[gone(), gone()]);
    let (rows, _) = pass(&mut forge, &dir, true);
    assert!(forge.cancelled.is_empty());
    assert!(rows[0].starts_with("would cancel merge run 51273419333 of pull request #1656"));
    assert!(!dir.exists());
}

#[test]
fn queue_run_refused_cancel_is_tried_again() {
    let root = tempfile::tempdir().unwrap();
    let mut forge = Forge::new(&[gone(), gone(), gone(), gone()]);
    forge.fails = Some("refused: GitHub answered with a client error");
    let (rows, _) = pass(&mut forge, root.path(), false);
    assert!(rows[0].starts_with("cancel of merge run 51273419333 failed"));
    forge.fails = None;
    pass(&mut forge, root.path(), false);
    assert_eq!(forge.cancelled, [51273419333]);
}

#[test]
fn queue_run_unanswered_cancel_waits_before_it_is_sent_again() {
    let root = tempfile::tempdir().unwrap();
    let mut forge = Forge::new(&[gone(), gone(), gone(), gone(), gone()]);
    forge.lost = true;
    forge.ledger = Some(root.path().join("cancelled-queue-runs.json"));
    let (rows, _) = pass(&mut forge, root.path(), false);
    assert!(rows[0].starts_with("cancel of merge run 51273419333 failed"));
    let soon = pass_at(&mut forge, "o/r", root.path(), false, NOW + 599);
    assert_eq!(soon, (Vec::new(), Vec::new()));
    assert_eq!(forge.cancelled, [51273419333]);
    forge.lost = false;
    // Ten minutes, with room for the time the first pass itself took.
    pass_at(&mut forge, "o/r", root.path(), false, NOW + 610);
    assert_eq!(forge.cancelled, [51273419333; 2]);
}

#[test]
fn queue_run_cancel_is_timed_when_it_is_sent() {
    let root = tempfile::tempdir().unwrap();
    let mut forge = Forge::new(&[gone(), gone()]);
    forge.lost = true;
    cancel_gone(&mut forge, "o/r", root.path(), false, NOW, |_| {
        std::thread::sleep(Duration::from_millis(1100))
    });
    let ledger = fs::read_to_string(root.path().join("cancelled-queue-runs.json")).unwrap();
    let receipts: Value = serde_json::from_str(&ledger).unwrap();
    let sent = receipts["o/r"]["51273419333"].as_i64().unwrap();
    assert!(sent > NOW, "{receipts}");
}

#[test]
fn queue_run_receipts_stored_under_another_letter_case_still_count() {
    // As an earlier version wrote them, alone and beside the lower-case name.
    for stored in [
        r#"{"O/R":{"51273419333":null}}"#,
        r#"{"O/R":{"51273419333":null},"o/r":{"51273419333":1}}"#,
    ] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("cancelled-queue-runs.json"), stored).unwrap();
        let mut forge = Forge::new(&[gone()]);
        let quiet = pass_at(&mut forge, "O/R", root.path(), false, NOW);
        assert_eq!(quiet, (Vec::new(), Vec::new()), "{stored}");

        // A second orphan makes the pass read the receipts again before it cancels.
        let mut two = gone();
        two.runs.push(run("in_progress", "merge_group", BRANCH));
        two.runs[1]["id"] = json!(7);
        let mut forge = Forge::new(&[two.clone(), two]);
        pass_at(&mut forge, "O/R", root.path(), false, NOW);
        assert_eq!(forge.cancelled, [7], "{stored}");
    }
}

#[test]
fn queue_run_receipts_of_another_repository_are_kept() {
    let root = tempfile::tempdir().unwrap();
    let mut forge = Forge::new(&[gone(), gone()]);
    pass_at(&mut forge, "o/r", root.path(), false, NOW);
    let mut other = gone();
    other.runs[0]["id"] = json!(7);
    let mut second = Forge::new(&[other.clone(), other]);
    pass_at(&mut second, "o/other", root.path(), false, NOW);
    assert_eq!(second.cancelled, [7]);
    let mut third = Forge::new(&[gone()]);
    // The same repository, spelled with other letter case.
    let again = pass_at(&mut third, "O/R", root.path(), false, NOW);
    assert_eq!(again, (Vec::new(), Vec::new()));
}
