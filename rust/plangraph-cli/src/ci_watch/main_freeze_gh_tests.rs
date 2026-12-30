use super::github::Github;
use super::main_freeze::{Diagnosis, Effects, FreezeState, Kind};
use super::main_freeze_gh::*;
use super::route_or_define;
use super::Task;
use crate::land::main_gh::{matrix_from_toml, FileLedger, GhSource, MATRIX};
use crate::land::main_state::{observe, Answer, Blocking, Failure, State, MIN_STALL_SECS};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// `CI_WATCH_DELIVER_CMD` is process-wide: the tests that set it take this lock.
pub(super) static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// One full push attempt whose job inventory can change on the cancellation read.
struct ProgressRun {
    now: i64,
    initial: Progress,
    refreshed: Progress,
    job_reads: usize,
    latest_read: bool,
    verbs: Vec<(u64, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Progress {
    Idle,
    Job,
    Step,
    StepAfterWorkflowRead,
    Finished,
    FinishedDuringFinalJobs,
    Rerun,
    RerunDuringFinalJobs,
    Unreadable,
}

impl ProgressRun {
    /// The full attempt has outlived the usual narrowed push run.
    fn started(&self) -> i64 {
        self.now - 3 * MIN_STALL_SECS
    }

    /// The observer reads twice before the watcher refreshes the stalled attempt.
    fn progress(&self) -> Progress {
        if self.job_reads > 2 && self.initial != Progress::Unreadable {
            match self.refreshed {
                Progress::StepAfterWorkflowRead if self.latest_read => Progress::Step,
                Progress::StepAfterWorkflowRead => Progress::Idle,
                Progress::FinishedDuringFinalJobs if self.job_reads >= 4 => Progress::Finished,
                Progress::RerunDuringFinalJobs if self.job_reads >= 4 => Progress::Rerun,
                Progress::FinishedDuringFinalJobs | Progress::RerunDuringFinalJobs => {
                    Progress::Idle
                }
                refreshed => refreshed,
            }
        } else {
            self.initial
        }
    }
}

impl Github for ProgressRun {
    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        assert_eq!(endpoint, "actions/runs/5/attempts/1/jobs?per_page=100");
        assert_eq!(field, Some("jobs"));
        self.job_reads += 1;
        let progress = self.progress();
        if progress == Progress::Unreadable {
            return Err("jobs unreadable".into());
        }
        let completion = |active| {
            timestamp(if active {
                self.now - 60
            } else {
                self.started() + 60
            })
        };
        Ok(vec![
            json!({
                "name": "Rust workspace on Linux: fmt, clippy, tests",
                "status": "in_progress",
                "steps": [{"status": "completed", "completed_at": completion(progress == Progress::Step)}]
            }),
            json!({
                "name": "Select suites for this change", "status": "completed",
                "conclusion": "success", "completed_at": completion(progress == Progress::Job)
            }),
        ])
    }

    fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        assert_eq!(field, Some("workflow_runs"));
        match endpoint {
            "actions/workflows/tests.yml/runs?head_sha=tip&per_page=100" => Ok(vec![json!({
                "id": 5, "head_sha": "tip", "head_branch": "main", "event": "push", "run_attempt": 1
            })]),
            "actions/workflows/tests.yml/runs?branch=main&event=push&status=success&per_page=20" => {
                Ok(vec![json!({
                    "run_started_at": timestamp(self.started() - 600),
                    "updated_at": timestamp(self.started())
                })])
            }
            _ => panic!("unexpected listing {endpoint}"),
        }
    }

    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        let status = if self.progress() == Progress::Finished {
            "completed"
        } else {
            "in_progress"
        };
        Ok(match endpoint {
            "branches/main/protection" => json!({
                "allow_force_pushes": {"enabled": false}, "allow_deletions": {"enabled": false}
            }),
            "git/ref/heads/main" => json!({"object": {"sha": "tip"}}),
            "actions/runs/5" => {
                self.latest_read = true;
                json!({"run_attempt": if self.progress() == Progress::Rerun { 2 } else { 1 }, "status": status})
            }
            "actions/runs/5/attempts/1" => json!({
                "status": status, "run_started_at": timestamp(self.started())
            }),
            _ => panic!("unexpected read {endpoint}"),
        })
    }

    fn log(&mut self, _: u64) -> Result<String, String> {
        panic!("unexpected log read")
    }

    fn rerun(&mut self, _: u64) -> Result<(), String> {
        panic!("unexpected direct rerun")
    }

    fn run_verb(&mut self, run: u64, verb: &str) -> Result<(), String> {
        self.verbs.push((run, verb.into()));
        Ok(())
    }
}

/// Render a fixture time in GitHub's format.
fn timestamp(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap()
        .to_rfc3339()
}

/// Exercise the observation and recovery paths with recorded responses only.
#[test]
fn a_full_main_attempt_is_cancelled_only_after_progress_stops() {
    use Progress::*;
    let now = chrono::Utc::now().timestamp();
    for (initial, refreshed, state, cancel) in [
        (Job, Idle, "pending", false),
        (Step, Idle, "pending", false),
        (Idle, Idle, "red", true),
        (Idle, Step, "red", false),
        (Idle, StepAfterWorkflowRead, "red", false),
        (Idle, Finished, "red", false),
        (Idle, FinishedDuringFinalJobs, "red", false),
        (Idle, Rerun, "red", false),
        (Idle, RerunDuringFinalJobs, "red", false),
        (Idle, Unreadable, "red", false),
        (Unreadable, Unreadable, "unknown", false),
    ] {
        let case = format!("{initial:?} then {refreshed:?}");
        let dir = tempfile::tempdir().unwrap();
        let mut source = GhSource {
            gh: ProgressRun {
                now,
                initial,
                refreshed,
                job_reads: 0,
                latest_read: false,
                verbs: vec![],
            },
            branch: "main".into(),
            now: || chrono::Utc::now().timestamp(),
            land_app: None,
        };
        let mut ledger = FileLedger {
            path: dir.path().join("tips.json"),
            descends: |_: &str, _: &str| unreachable!(),
        };
        let answer = observe(&mut source, &mut ledger, &matrix_from_toml(MATRIX).unwrap());
        let observed = match &answer.state {
            State::Pending => "pending",
            State::Red { blocking } if blocking.len() == 1 && blocking[0].stalled => "red",
            State::StateUnknown { failing_read } if failing_read.contains("jobs unreadable") => {
                "unknown"
            }
            other => panic!("{case}: unexpected state {other:?}"),
        };
        assert_eq!(observed, state, "{case}");
        if state != "unknown" {
            assert_eq!(answer.bound_t, MIN_STALL_SECS, "{case}");
        }
        let mut fx = GhEffects {
            gh: &mut source.gh,
            repo: "o/r".into(),
            dir: dir.path(),
            define: |_: &mut Task| panic!("unexpected fix task"),
            close: |_: &str| panic!("unexpected task close"),
        };
        pass(dir.path(), &answer, &BTreeMap::new(), &mut fx, now).unwrap();
        let expected = if cancel {
            vec![(5, "cancel".to_owned())]
        } else {
            vec![]
        };
        assert_eq!(source.gh.verbs, expected, "{case}");
        let saved: FreezeState =
            serde_json::from_slice(&std::fs::read(dir.path().join("main-freeze.json")).unwrap())
                .unwrap();
        assert_eq!(
            saved.pending.map(|request| request.kind),
            cancel.then_some(Kind::Cancel),
            "{case}"
        );
        assert_eq!(
            saved.budgets.get(&5).map(|budget| budget.stall),
            cancel.then_some(1),
            "{case}"
        );
    }
}

/// Recorded GitHub replies for run 5: attempt 1 failed in job 11 whose log names a known flake.
#[derive(Default)]
struct Recorded {
    verbs: Vec<(u64, String)>,
    latest: u64,
    busy: bool,
}

const LOG: &str = "running 1 test\ntest flaky::test ... FAILED\n";

impl Github for Recorded {
    fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        assert!(endpoint.contains("/jobs"));
        Ok(vec![
            json!({"id": 11, "name": "rust", "conclusion": "failure"}),
            json!({"id": 12, "name": "scrub", "conclusion": "success"}),
        ])
    }
    fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        Err("unused".into())
    }
    fn log(&mut self, job: u64) -> Result<String, String> {
        assert_eq!(job, 11, "only failed jobs are read");
        Ok(LOG.into())
    }
    fn rerun(&mut self, _: u64) -> Result<(), String> {
        Err("unused".into())
    }
    fn run_verb(&mut self, run: u64, verb: &str) -> Result<(), String> {
        self.verbs.push((run, verb.into()));
        Ok(())
    }
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        if endpoint == "actions/runs/5" {
            return Ok(if self.busy {
                json!({"run_attempt": self.latest, "status": "in_progress"})
            } else {
                json!({"run_attempt": self.latest, "status": "completed", "conclusion": "failure"})
            });
        }
        Ok(json!({"status": "completed", "conclusion": "failure"}))
    }
}

fn flakes() -> BTreeMap<String, String> {
    BTreeMap::from([("flaky::test".to_owned(), "plangraph:FLAKE-X".to_owned())])
}

/// A completed pinned attempt cannot override a busy workflow at the rerun boundary.
#[test]
fn a_busy_workflow_does_not_reserve_a_rerun_from_an_old_completed_status() {
    let dir = tempfile::tempdir().unwrap();
    let mut gh = Recorded {
        latest: 1,
        busy: true,
        ..Recorded::default()
    };
    let mut fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: |_: &mut Task| panic!("unexpected fix task"),
        close: |_: &str| panic!("unexpected task close"),
    };
    pass(dir.path(), &red(100), &flakes(), &mut fx, 100).unwrap();
    assert!(gh.verbs.is_empty());
    let saved: FreezeState =
        serde_json::from_slice(&std::fs::read(dir.path().join("main-freeze.json")).unwrap())
            .unwrap();
    assert!(saved.pending.is_none() && saved.budgets.is_empty());
}

fn red(at: i64) -> Answer {
    let blocking = Blocking {
        run: 5,
        event: "push".into(),
        attempt: 1,
        stalled: false,
        failures: vec![Failure::Suite {
            suite: "rust".into(),
            tests: vec![],
        }],
    };
    Answer {
        tip: "tip".into(),
        state: State::Red {
            blocking: vec![blocking],
        },
        runs: vec![],
        bound_t: 1800,
        at,
    }
}

#[test]
fn the_effects_read_the_recorded_attempt_and_request_one_failed_job_rerun() {
    let dir = tempfile::tempdir().unwrap();
    let mut gh = Recorded {
        latest: 1,
        ..Recorded::default()
    };
    let mut fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: |_: &mut Task| Ok(false),
        close: |_: &str| Ok(true),
    };
    assert_eq!(fx.attempts(5).unwrap(), (1, true));
    let d: Diagnosis = fx.diagnose(5, 1);
    assert_eq!(d.tests, vec!["flaky::test".to_owned()]);
    assert!(!d.incomplete);
    fx.request(5, Kind::RerunFailed).unwrap();
    assert_eq!(gh.verbs, vec![(5, "rerun-failed".to_owned())]);
}

#[test]
fn a_pass_reruns_the_flake_once_records_the_budget_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut gh = Recorded {
        latest: 1,
        ..Recorded::default()
    };
    {
        let mut fx = GhEffects {
            gh: &mut gh,
            repo: "o/r".into(),
            dir: dir.path(),
            define: |_: &mut Task| Ok(false),
            close: |_: &str| Ok(true),
        };
        let out = pass(dir.path(), &red(100), &flakes(), &mut fx, 100).unwrap();
        assert!(out.iter().any(|l| l.starts_with("requested RerunFailed")));
    }
    // A restarted watcher reads the persisted pending request: no second request while it is unreconciled.
    let mut fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: |_: &mut Task| Ok(false),
        close: |_: &str| Ok(true),
    };
    pass(dir.path(), &red(200), &flakes(), &mut fx, 200).unwrap();
    assert_eq!(gh.verbs.len(), 1);
}

#[test]
fn a_spent_budget_is_published_for_routing() {
    let dir = tempfile::tempdir().unwrap();
    let mut gh = Recorded {
        latest: 1,
        ..Recorded::default()
    };
    let mut fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: |_: &mut Task| Ok(true),
        close: |_: &str| Ok(true),
    };
    let mut a = red(100);
    if let State::Red { blocking } = &mut a.state {
        blocking[0].failures = vec![Failure::Workflow { attempt: 1 }];
    }
    pass(dir.path(), &a, &flakes(), &mut fx, 100).unwrap();
    gh.latest = 2;
    let mut fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: |_: &mut Task| Ok(true),
        close: |_: &str| Ok(true),
    };
    let mut b = red(300);
    if let State::Red { blocking } = &mut b.state {
        blocking[0].attempt = 2;
        blocking[0].failures = vec![Failure::Workflow { attempt: 2 }];
    }
    pass(dir.path(), &b, &flakes(), &mut fx, 300).unwrap();
    let published: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("alerts.json")).unwrap()).unwrap();
    let alerts = published["alerts"].as_array().unwrap();
    assert!(alerts
        .iter()
        .any(|a| a["kind"] == "recovery_budget_spent" && a["due"] == "routing"));
}

#[test]
fn a_train_failure_reaches_its_recorded_writer_and_defines_no_fix_lane() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("owners.json"),
        json!({"prs": {"7": "batch35"}, "writers": {"batch35": "writer-1"}, "successors": {"writer-1": "writer-2"}}).to_string(),
    )
    .unwrap();
    let script = pg_worker_core::executable_test_support::write_ready_script(
        dir.path(),
        "deliver.sh",
        "#!/bin/sh\n[ \"$#\" -gt 0 ] || exit 0\necho \"$1\" > \"$2.sent\"\n",
    );
    let env = ENV.lock().unwrap();
    std::env::set_var("CI_WATCH_DELIVER_CMD", &script);
    let mut task = Task {
        key: "plangraph:CI-FIX-1".into(),
        head: "pr-7".into(),
        pr: Some(7),
        run_id: 9,
        job: "rust".into(),
        test: "t::fails".into(),
        excerpt: "log tail".into(),
        priority: 10,
        keeper_defined: false,
        keeper_key: None,
        sha: None,
        sightings: vec![],
    };
    let mut keeper_called = false;
    let handled = route_or_define(dir.path(), &mut task, 100, |_| {
        keeper_called = true;
        Ok(true)
    });
    std::env::remove_var("CI_WATCH_DELIVER_CMD");
    drop(env);
    assert!(handled.unwrap() && !keeper_called, "no unassigned fix lane");
    let records = load_failures(dir.path()).unwrap();
    assert_eq!(
        records[0].delivered_to.as_deref(),
        Some("writer-2"),
        "the successor holds the batch"
    );
    let sent = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().ends_with(".sent"))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(sent.path()).unwrap().trim(),
        "writer-2"
    );
    // An unowned PR stays in the local ledger. Main still takes the keeper path.
    let mut other = task.clone();
    other.pr = Some(8);
    other.head = "pr-8".into();
    assert!(!route_or_define(dir.path(), &mut other, 100, |_| panic!("PR keeper lane")).unwrap());
    other.pr = None;
    assert!(!route_or_define(dir.path(), &mut other, 100, |_| panic!(
        "unresolved PR keeper lane"
    ))
    .unwrap());
    other.head = "main".into();
    assert!(route_or_define(dir.path(), &mut other, 100, |_| Ok(true)).unwrap());
}

#[test]
fn two_blocking_runs_with_the_same_diagnosis_share_one_fix_task_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut gh = Recorded {
        latest: 1,
        ..Recorded::default()
    };
    let fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: |_: &mut Task| Ok(false),
        close: |_: &str| Ok(true),
    };
    let d = Diagnosis {
        tests: vec!["same::test".into()],
        incomplete: false,
        ..Diagnosis::default()
    };
    let (a, b) = (
        fx.fix_task_key(5, 0, &d).unwrap(),
        fx.fix_task_key(6, 0, &d).unwrap(),
    );
    assert_eq!(a, b);
    assert_eq!(
        fx.fix_task_key(5, 1, &d).unwrap(),
        format!("{a}-e1"),
        "a later red episode of the same run gets a new task key"
    );
    assert_eq!(
        a,
        fx.fix_task_key(5, 0, &d).unwrap(),
        "the key is stable across retries"
    );
}

#[test]
fn two_passes_never_send_the_same_record_twice() {
    use super::batch_failure::{Deliver, FailureRecord, Owners};
    use std::sync::{Arc, Mutex};
    #[derive(Clone)]
    struct Counting(Arc<Mutex<Vec<String>>>);
    impl Deliver for Counting {
        fn send(&mut self, _: &str, record: &FailureRecord) -> Result<(), String> {
            self.0.lock().unwrap().push(record.id.clone());
            std::thread::sleep(std::time::Duration::from_millis(150));
            Ok(())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let owners = Owners {
        prs: [("7".to_owned(), "b".to_owned())].into(),
        writers: [("b".to_owned(), "w1".to_owned())].into(),
        successors: Default::default(),
    };
    let task = Task {
        key: "k".into(),
        head: "pr-7".into(),
        pr: Some(7),
        run_id: 1,
        job: "j".into(),
        test: "t".into(),
        excerpt: "x".into(),
        priority: 10,
        keeper_defined: false,
        keeper_key: None,
        sha: None,
        sightings: vec![],
    };
    update_failures(dir.path(), |records| {
        Ok(super::batch_failure::record_failure(
            records, &owners, &task, 0,
        ))
    })
    .unwrap();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let path = dir.path().to_owned();
    let owners = Arc::new(owners);
    let passes: Vec<_> = (0..2)
        .map(|_| {
            let (p, o, s) = (path.clone(), owners.clone(), sent.clone());
            std::thread::spawn(move || deliver_pending(&p, &o, &mut Counting(s), &|| 10).unwrap())
        })
        .collect();
    for t in passes {
        t.join().unwrap();
    }
    assert_eq!(
        sent.lock().unwrap().len(),
        1,
        "the claim keeps the second pass from sending it again"
    );
    let r = &load_failures(dir.path()).unwrap()[0];
    assert!(r.claim.is_none() && r.delivered_to.as_deref() == Some("w1"));
}

#[test]
fn green_then_red_of_the_same_run_creates_a_new_keeper_item() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let dir = tempfile::tempdir().unwrap();
    let mut gh = Recorded {
        latest: 1,
        ..Recorded::default()
    };
    let items = Rc::new(RefCell::new(BTreeMap::<String, (bool, String)>::new()));
    let created: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let cancelled: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let items_d = items.clone();
    let created_d = created.clone();
    let items_c = items.clone();
    let cancelled_c = cancelled.clone();
    let mut fx = GhEffects {
        gh: &mut gh,
        repo: "o/r".into(),
        dir: dir.path(),
        define: move |task: &mut Task| {
            let key = task.keeper_key.clone().unwrap_or_else(|| task.key.clone());
            let marker = format!("[ci-watch-run:{}]", task.run_id);
            let mut store = items_d.borrow_mut();
            if let Some((terminal, desc)) = store.get(&key) {
                if !*terminal || desc.contains(&marker) {
                    task.keeper_key = Some(key);
                    return Ok(true);
                }
            }
            store.insert(key.clone(), (false, marker));
            task.keeper_key = Some(key.clone());
            created_d.borrow_mut().push(key);
            Ok(true)
        },
        close: move |key: &str| {
            if let Some(entry) = items_c.borrow_mut().get_mut(key) {
                entry.0 = true;
            }
            cancelled_c.borrow_mut().push(key.to_owned());
            Ok(true)
        },
    };
    let no_flakes = BTreeMap::new();
    let green = Answer {
        tip: "tip".into(),
        state: State::Green,
        runs: vec![],
        bound_t: 1800,
        at: 200,
    };
    pass(dir.path(), &red(100), &no_flakes, &mut fx, 100).unwrap();
    pass(dir.path(), &green, &no_flakes, &mut fx, 200).unwrap();
    pass(dir.path(), &red(300), &no_flakes, &mut fx, 300).unwrap();
    let base = super::fix_key::fix_key("o/r", "main", "flaky::test");
    let e1 = format!("{base}-e1");
    assert_eq!(*cancelled.borrow(), vec![base.clone()]);
    assert_eq!(*created.borrow(), vec![base, e1]);
}
