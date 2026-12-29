//! The runs the landing tick stops, and the ones it leaves alone.
use super::{stops, Ctx};
use crate::ci_watch::github::Github;
use serde_json::{json, Value};
use std::{cell::RefCell, fs, path::Path, time::Duration};

const SLUG: &str = "fleet/plangraph";
const WORKFLOW: &str = ".github/workflows/tests.yml";

/// GitHub's running runs, branches, queue and pull requests. The run list ignores the event of a
/// query, so the step itself must tell the runs apart.
#[derive(Default, Clone)]
struct Forge {
    runs: Vec<Value>,
    branches: Vec<(String, &'static str)>,
    queued: Vec<&'static str>,
    pulls: Vec<Value>,
    broken: Option<&'static str>,
    /// A branch that is there again after the queue was read this often.
    returns: Option<(usize, String, &'static str)>,
    queue_reads: usize,
    refuses: bool,
    cancelled: Vec<u64>,
}

impl Forge {
    fn fails(&self, read: &str) -> Result<(), String> {
        match self.broken {
            Some(broken) if broken == read => Err("GitHub is away".into()),
            _ => Ok(()),
        }
    }
}

impl Github for Forge {
    fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        if let Some(query) = endpoint.strip_prefix("actions/runs?event=") {
            self.fails("runs")?;
            let status = query.split_once("status=").unwrap().1;
            let status = status.split('&').next().unwrap();
            let runs = self.runs.iter().filter(|run| run["status"] == status);
            return Ok(runs.cloned().collect());
        }
        if let Some(prefix) = endpoint.strip_prefix("git/matching-refs/heads/") {
            self.fails("refs")?;
            let found = self.branches.iter().filter(|(n, _)| n.starts_with(prefix));
            return Ok(found
                .map(|(name, tip)| {
                    json!({"ref": format!("refs/heads/{name}"), "object": {"sha": tip}})
                })
                .collect());
        }
        assert!(endpoint.starts_with("pulls?head=fleet:"), "{endpoint}");
        self.fails("pulls")?;
        Ok(self.pulls.clone())
    }
    fn graphql(&mut self, _: &str, _: &[(&str, &str)]) -> Result<Value, String> {
        self.fails("queue")?;
        let nodes: Vec<_> = self
            .queued
            .iter()
            .map(|oid| json!({"headCommit": {"oid": oid}}))
            .collect();
        self.queue_reads += 1;
        let reads = self.queue_reads;
        if let Some((_, name, tip)) = self.returns.take_if(|(after, ..)| *after == reads) {
            self.branches.push((name, tip));
        }
        Ok(json!({"data": {"repository": {"mergeQueue": {"entries": {
            "pageInfo": {"hasNextPage": false}, "nodes": nodes}}}}}))
    }
    fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        Err("not used".into())
    }
    fn log(&mut self, _: u64) -> Result<String, String> {
        Err("not used".into())
    }
    fn rerun(&mut self, _: u64) -> Result<(), String> {
        panic!("the tick never reruns a run")
    }
    fn run_verb(&mut self, run: u64, verb: &str) -> Result<(), String> {
        assert_eq!(verb, "cancel");
        if self.refuses {
            return Err("refused: GitHub answered with a client error".into());
        }
        self.cancelled.push(run);
        Ok(())
    }
}

fn run(id: u64, event: &str, branch: &str, sha: &str) -> Value {
    json!({"id": id, "status": "in_progress", "event": event, "head_branch": branch,
        "head_sha": sha, "path": WORKFLOW, "head_repository": {"full_name": SLUG},
        "created_at": "2026-12-25T08:00:00Z"})
}

fn merge_run(id: u64, pr: u64, sha: &str) -> Value {
    let branch = format!("gh-readonly-queue/main/pr-{pr}-base");
    run(id, "merge_group", &branch, sha)
}

fn pull(number: u64, branch: &str, sha: &str, state: &str) -> Value {
    let closed_at = (state == "closed").then_some("2026-12-25T09:00:00Z");
    json!({"number": number, "state": state, "closed_at": closed_at,
        "head": {"ref": branch, "sha": sha, "repo": {"full_name": SLUG}}})
}

/// A dropped group, an older head and a closed pull request.
fn thrown_away() -> Forge {
    Forge {
        runs: vec![
            merge_run(1, 5, "m1"),
            run(2, "pull_request", "work/six", "old"),
            run(3, "pull_request", "work/seven", "c7"),
        ],
        branches: vec![("work/six".into(), "new")],
        pulls: vec![
            pull(6, "work/six", "new", "open"),
            pull(7, "work/seven", "c7", "closed"),
        ],
        ..Forge::default()
    }
}

/// One step: its rows, whether it could read, and how long it waited.
fn step(forge: &mut Forge, home: &Path, act: bool) -> (Vec<Value>, Result<(), String>, u64) {
    step_with_modes(forge, home, act, act)
}

fn step_with_modes(
    forge: &mut Forge,
    home: &Path,
    act: bool,
    stops_act: bool,
) -> (Vec<Value>, Result<(), String>, u64) {
    fs::create_dir_all(super::state::dir(home)).unwrap();
    let python = || std::process::Command::new("false");
    let ctx = Ctx {
        home,
        run_state: &home.join(".local/state/plangraph"),
        review_mirror: None,
        repo: home,
        slug: SLUG,
        act,
        selection: crate::land_queue::handover::Selection::None,
        stops_act,
        now: 1_798_200_000,
        python: &python,
        unread: Vec::new(),
    };
    let waited = RefCell::new(0);
    let wait = |time: Duration| *waited.borrow_mut() += time.as_secs();
    let (rows, read) = stops::step(&ctx, forge, &wait);
    let waited = *waited.borrow();
    (rows, read, waited)
}

fn said(rows: &[Value]) -> Vec<(u64, &str, &str, &str)> {
    rows.iter()
        .map(|row| {
            (
                row["run"].as_u64().unwrap(),
                row["head"].as_str().unwrap(),
                row["outcome"].as_str().unwrap(),
                row["reason"].as_str().unwrap(),
            )
        })
        .collect()
}

fn log(home: &Path) -> usize {
    fs::read_to_string(super::state::dir(home).join("stops.jsonl"))
        .map_or(0, |text| text.lines().count())
}

const GONE: &str = "its queue branch and queue entry are gone";
const OLDER: &str = "a newer head of its pull request replaced it";
const CLOSED: &str = "its pull request is closed";

#[test]
fn each_thrown_away_run_is_stopped_once_with_its_reason() {
    let home = tempfile::tempdir().unwrap();
    let mut forge = thrown_away();
    let (rows, read, waited) = step(&mut forge, home.path(), true);
    read.unwrap();
    assert_eq!(forge.cancelled, [1, 2, 3]);
    assert_eq!(
        said(&rows),
        [
            (1, "m1", "stopped", GONE),
            (2, "old", "stopped", OLDER),
            (3, "c7", "stopped", CLOSED)
        ]
    );
    // The two readings of the list lie a minute apart.
    assert!(waited >= 60);
    let (rows, _, waited) = step(&mut forge, home.path(), true);
    assert_eq!((rows.len(), waited, log(home.path())), (0, 0, 3));
    assert_eq!(forge.cancelled, [1, 2, 3]);
}

#[test]
fn a_run_whose_result_still_counts_is_left_alone() {
    let mut fork = run(8, "pull_request", "work/seven", "c7");
    fork["head_repository"] = json!({"full_name": "someone/plangraph"});
    let mut other = run(9, "pull_request", "work/seven", "c7");
    other["path"] = json!(".github/workflows/release.yml");
    let mut forge = Forge {
        runs: vec![
            // Its queue branch stands; its commit is in the queue.
            merge_run(1, 5, "m1"),
            merge_run(2, 4, "m2"),
            // The newest head of an open pull request, also when its listing lags behind.
            run(3, "pull_request", "work/six", "new"),
            run(4, "pull_request", "work/lag", "pushed"),
            run(5, "pull_request", "main", "c7"),
            run(6, "schedule", "main", "c7"),
            run(7, "push", "work/seven", "c7"),
            fork,
            other,
            // No pull request is known for the branch.
            run(10, "pull_request", "work/nobody", "c7"),
        ],
        branches: vec![
            ("gh-readonly-queue/main/pr-5-base".into(), "m1"),
            ("work/six".into(), "new"),
            ("work/lag".into(), "pushed"),
        ],
        queued: vec!["m2"],
        pulls: vec![
            pull(6, "work/six", "new", "open"),
            pull(8, "work/lag", "before", "open"),
            pull(7, "work/seven", "c7", "closed"),
            pull(9, "main", "c7", "closed"),
        ],
        ..Forge::default()
    };
    let home = tempfile::tempdir().unwrap();
    let (rows, read, _) = step(&mut forge, home.path(), true);
    read.unwrap();
    assert!(forge.cancelled.is_empty(), "{rows:?}");
    assert!(rows.is_empty(), "{rows:?}");
}

#[test]
fn nothing_is_stopped_that_cannot_be_read() {
    for broken in ["runs", "refs", "queue", "pulls"] {
        let home = tempfile::tempdir().unwrap();
        let mut forge = thrown_away();
        forge.broken = Some(broken);
        let (_, read, _) = step(&mut forge, home.path(), true);
        assert!(read.is_err(), "{broken}");
        assert!(forge.cancelled.is_empty(), "{broken}");
    }
}

#[test]
fn a_group_back_in_the_queue_is_not_stopped() {
    // Back before the second reading, and back between it and the read right before the cancel.
    for after in [1, 2] {
        let home = tempfile::tempdir().unwrap();
        let mut forge = Forge {
            runs: vec![merge_run(1, 5, "m1")],
            returns: Some((after, "gh-readonly-queue/main/pr-5-base".into(), "m1")),
            ..Forge::default()
        };
        let (rows, read, _) = step(&mut forge, home.path(), true);
        read.unwrap();
        assert!(
            rows.is_empty() && forge.cancelled.is_empty(),
            "{after}: {rows:?}"
        );
    }
}

/// The branch of closed pull request 7, standing at `tip`, with one run of that commit.
fn closed_branch(pushed_at: &str, tip: &'static str) -> Forge {
    let mut again = run(1, "pull_request", "work/seven", tip);
    again["created_at"] = json!(pushed_at);
    Forge {
        runs: vec![again],
        branches: vec![("work/seven".into(), tip)],
        pulls: vec![pull(7, "work/seven", "c7", "closed")],
        ..Forge::default()
    }
}

#[test]
fn a_reused_branch_keeps_the_run_of_a_pull_request_not_listed_yet() {
    // A newer commit than the closed head, and a run of the closed head's commit made after
    // the close: either may be that of a new pull request.
    for (made, tip) in [
        ("2026-12-25T10:00:00Z", "fresh"),
        ("2026-12-25T10:00:00Z", "c7"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut forge = closed_branch(made, tip);
        let (rows, read, _) = step(&mut forge, home.path(), true);
        read.unwrap();
        assert!(
            rows.is_empty() && forge.cancelled.is_empty(),
            "{tip}: {rows:?}"
        );
    }
    // The run of the closed pull request itself, its branch kept.
    let home = tempfile::tempdir().unwrap();
    let mut forge = closed_branch("2026-12-25T08:00:00Z", "c7");
    let (rows, read, _) = step(&mut forge, home.path(), true);
    read.unwrap();
    assert_eq!(said(&rows), [(1, "c7", "stopped", CLOSED)]);
    // When the close cannot be read, nothing is stopped.
    let home = tempfile::tempdir().unwrap();
    let mut forge = closed_branch("2026-12-25T08:00:00Z", "c7");
    forge.pulls[0]["closed_at"] = Value::Null;
    let (_, read, _) = step(&mut forge, home.path(), true);
    assert!(read.is_err() && forge.cancelled.is_empty());
}

#[test]
fn a_refused_stop_is_no_success() {
    let home = tempfile::tempdir().unwrap();
    let mut forge = thrown_away();
    forge.refuses = true;
    let (rows, _, _) = step(&mut forge, home.path(), true);
    let outcomes: Vec<_> = said(&rows).iter().map(|row| row.2).collect();
    assert_eq!(outcomes, ["failed", "failed", "failed"], "{rows:?}");
}

#[test]
fn the_shadow_stops_nothing_and_writes_each_run_once() {
    let home = tempfile::tempdir().unwrap();
    let mut forge = thrown_away();
    for expected in [3, 0] {
        let (rows, read, waited) = step(&mut forge, home.path(), false);
        read.unwrap();
        let outcomes: Vec<_> = said(&rows).iter().map(|row| row.2).collect();
        assert_eq!(outcomes, vec!["would-stop"; expected], "{rows:?}");
        assert_eq!(waited, 0);
    }
    let shadow = fs::read_to_string(super::state::dir(home.path()).join("stops.jsonl")).unwrap();
    let ids = shadow.lines().map(|line| {
        let row: Value = serde_json::from_str(line).unwrap();
        assert_eq!(row["mode"], "shadow");
        row["run"].as_u64().unwrap()
    });
    assert!(ids.eq([1, 2, 3]));
    assert!(forge.cancelled.is_empty());
    assert_eq!(log(home.path()), 3);
    let (_, read, _) = step_with_modes(&mut forge, home.path(), true, false);
    read.unwrap();
    assert_eq!(log(home.path()), 6);

    let path = super::state::dir(home.path()).join("stops.jsonl");
    let mut torn = fs::read(&path).unwrap();
    torn.extend_from_slice(b"{\"reason\":\"\xe2\x82");
    fs::write(&path, &torn).unwrap();
    let (rows, read, _) = step(&mut forge, home.path(), false);
    read.unwrap();
    assert!(rows.is_empty(), "{rows:?}");
    assert_eq!(fs::read(path).unwrap(), torn);
}

#[test]
fn a_complete_final_preview_without_a_newline_is_already_logged() {
    let home = tempfile::tempdir().unwrap();
    let mut forge = thrown_away();
    step(&mut forge, home.path(), false).1.unwrap();
    let path = super::state::dir(home.path()).join("stops.jsonl");
    let mut saved = fs::read(&path).unwrap();
    assert_eq!(saved.pop(), Some(b'\n'));
    fs::write(&path, &saved).unwrap();

    let (rows, read, _) = step(&mut forge, home.path(), false);
    read.unwrap();
    assert!(rows.is_empty(), "{rows:?}");
    assert_eq!(fs::read(path).unwrap(), saved);
}

#[test]
fn the_stop_switch_is_separate() {
    let home = tempfile::tempdir().unwrap();
    let mut forge = thrown_away();
    let (rows, result, waited) = step_with_modes(&mut forge, home.path(), true, false);
    result.unwrap();
    assert_eq!(waited, 0);
    assert!(rows.iter().all(|row| row["outcome"] == "would-stop"));
    assert!(forge.cancelled.is_empty());

    let (rows, result, waited) = step_with_modes(&mut forge, home.path(), false, true);
    result.unwrap();
    assert_eq!(waited, 0);
    assert!(rows.iter().all(|row| row["outcome"] == "would-stop"));
    assert!(forge.cancelled.is_empty());

    let (rows, result, waited) = step_with_modes(&mut forge, home.path(), true, true);
    result.unwrap();
    assert!(waited > 0);
    assert!(rows.iter().any(|row| row["outcome"] == "stopped"));
    assert!(!forge.cancelled.is_empty());

    let home = tempfile::tempdir().unwrap();
    let mut forge = thrown_away();
    let ctx = Ctx {
        home: home.path(),
        run_state: home.path(),
        review_mirror: None,
        repo: home.path(),
        slug: SLUG,
        act: true,
        selection: super::handover::Selection::Invalid,
        stops_act: true,
        now: 1_798_200_000,
        python: &|| std::process::Command::new("false"),
        unread: Vec::new(),
    };
    let tick = super::tick(
        &ctx,
        &mut super::World {
            gh: &mut forge,
            main: &mut || panic!("queue judgement is disabled for an invalid admission scope"),
            items: &mut || panic!("queue judgement is disabled for an invalid admission scope"),
            admit: &mut |_, _| panic!("the invalid admission scope cannot queue a head"),
            wait: &|_| {},
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        tick["unreadable"],
        json!([super::handover::INVALID_SELECTION])
    );
    assert!(!forge.cancelled.is_empty());
}
