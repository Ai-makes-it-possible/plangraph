use super::*;
use crate::land::main_gh::{matrix_from_toml, FileLedger, GhSource, MATRIX};
use crate::land::main_state::{observe, MIN_STALL_SECS};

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
    JobAfterFinalJobs,
    Finished,
    FinishedDuringFinalJobs,
    Rerun,
    RerunDuringFinalJobs,
    RerunDuringLastJobRead,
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
                Progress::JobAfterFinalJobs if self.job_reads > 4 => Progress::Job,
                Progress::JobAfterFinalJobs => Progress::Idle,
                Progress::FinishedDuringFinalJobs if self.job_reads >= 4 => Progress::Finished,
                Progress::RerunDuringFinalJobs if self.job_reads >= 4 => Progress::Rerun,
                Progress::RerunDuringLastJobRead if self.job_reads >= 5 => Progress::Rerun,
                Progress::FinishedDuringFinalJobs
                | Progress::RerunDuringFinalJobs
                | Progress::RerunDuringLastJobRead => Progress::Idle,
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
        (Idle, JobAfterFinalJobs, "red", false),
        (Idle, Finished, "red", false),
        (Idle, FinishedDuringFinalJobs, "red", false),
        (Idle, Rerun, "red", false),
        (Idle, RerunDuringFinalJobs, "red", false),
        (Idle, RerunDuringLastJobRead, "red", false),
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
