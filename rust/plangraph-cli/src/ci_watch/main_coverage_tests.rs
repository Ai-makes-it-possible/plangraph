use super::super::{
    main_freeze::{Diagnosis, Effects},
    main_freeze_gh::GhEffects,
    scan, Github, Result, Task,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

struct Fixture {
    runs: Vec<Value>,
    jobs_unavailable: bool,
    log_unavailable: bool,
    reruns: Vec<u64>,
    artifacts_observed: Vec<u64>,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            runs: vec![run(901, 1, "failure")],
            jobs_unavailable: false,
            log_unavailable: false,
            reruns: vec![],
            artifacts_observed: vec![],
        }
    }
}

/// Make a completed, trusted full main run on the fixture commit.
fn run(id: u64, attempt: u64, conclusion: &str) -> Value {
    json!({
        "id": id, "run_attempt": attempt, "event": "schedule", "status": "completed",
        "display_title": "Main full coverage", "head_branch": "main",
        "head_sha": "a".repeat(40), "conclusion": conclusion, "path": ".github/workflows/tests.yml",
        "repository": {"id": 7, "full_name": "example/repo"},
        "head_repository": {"id": 7, "full_name": "example/repo"}
    })
}

impl Github for Fixture {
    fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>> {
        if endpoint.ends_with("/statuses?per_page=100") {
            let row = &self.runs[0];
            return Ok(vec![json!({
                "context": "ci-main-coverage", "state": "success", "creator": {"id": 41898282},
                "description": format!("full run {} attempt {} suites v1:py,pg,rust,worker,spike,web,ui,help,pfix,lint,cross,test,guard,win,wcore", row["id"], row["run_attempt"])
            })]);
        }
        assert!(endpoint.ends_with("&branch=main"));
        assert_eq!(field, Some("workflow_runs"));
        Ok(self.runs.clone())
    }

    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>> {
        if endpoint == "pulls?state=open&per_page=100" {
            return Ok(vec![]);
        }
        assert!(
            self.runs.iter().any(|row| endpoint
                == format!(
                    "actions/runs/{}/attempts/{}/jobs?per_page=100",
                    row["id"], row["run_attempt"]
                )),
            "{endpoint}"
        );
        assert_eq!(field, Some("jobs"));
        if self.jobs_unavailable {
            return Err("temporary jobs outage".into());
        }
        Ok(vec![
            json!({"id":1, "name":"Python", "conclusion":"failure"}),
            json!({"id":2, "name":"Rust on Windows", "conclusion":"timed_out"}),
        ])
    }

    fn log(&mut self, job: u64) -> Result<String> {
        Ok(match job {
            1 => "FAILED tests/test_one.py::test_one",
            2 if self.log_unavailable => return Err("temporary logs outage".into()),
            2 => {
                "FAIL [ 0.02s] example::win example::test_two\nthread 'example::test_two' panicked"
            }
            _ => panic!("unexpected job {job}"),
        }
        .into())
    }

    fn rerun(&mut self, run: u64) -> Result<()> {
        self.reruns.push(run);
        Ok(())
    }

    fn flake_artifacts(&mut self, run: u64) -> Result<Vec<Value>> {
        self.artifacts_observed.push(run);
        Ok(vec![])
    }

    fn value(&mut self, endpoint: &str) -> Result<Value> {
        self.runs
            .iter()
            .find(|run| endpoint == format!("actions/runs/{}", run["id"]))
            .cloned()
            .ok_or_else(|| "unknown fixture run".into())
    }
}

/// Job and log outages defer delivery; repeated diagnoses share one incident and keep their sightings.
#[test]
fn red_baseline_waits_for_diagnosis_and_reuses_the_incident() {
    let root = tempfile::tempdir().unwrap();
    let mut fixture = Fixture::default();
    let mut created: Vec<Task> = Vec::new();
    let mut check = |fixture: &mut Fixture| {
        scan(
            fixture,
            "example/repo",
            root.path(),
            &BTreeMap::new(),
            false,
            |task| {
                created.push(task.clone());
                Ok(true)
            },
        )
        .unwrap()
    };
    fixture.jobs_unavailable = true;
    assert!(check(&mut fixture)
        .iter()
        .any(|line| line.contains("temporary jobs outage")));
    fixture.jobs_unavailable = false;
    fixture.log_unavailable = true;
    assert!(check(&mut fixture)
        .iter()
        .any(|line| line.contains("temporary logs outage")));
    assert!(!root.path().join("tasks.jsonl").exists());
    fixture.log_unavailable = false;
    check(&mut fixture);
    fixture.runs.insert(0, run(902, 1, "failure"));
    check(&mut fixture);
    assert_eq!(created.len(), 1);
    assert!(created[0].excerpt.contains("tests/test_one.py::test_one"));
    assert!(created[0].excerpt.contains("example::test_two"));
    assert!(!created[0].excerpt.contains("example::win"));
    let tasks = super::super::load_tasks(&root.path().join("tasks.jsonl")).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks
            .values()
            .next()
            .unwrap()
            .sightings
            .iter()
            .map(|row| row.run_id)
            .collect::<Vec<_>>(),
        [901, 902]
    );
}

/// A newer verified baseline keeps scan from filing incidents for recovered history after an outage.
#[test]
fn newer_green_baseline_skips_old_red_history() {
    let root = tempfile::tempdir().unwrap();
    let mut fixture = Fixture::default();
    fixture.runs.insert(0, run(902, 1, "success"));
    scan(
        &mut fixture,
        "example/repo",
        root.path(),
        &BTreeMap::new(),
        false,
        |_| panic!("a recovered run must not file a fix"),
    )
    .unwrap();
    assert_eq!(fixture.artifacts_observed, [902]);
}

/// Dedicated baselines use the same artifact, one-rerun and recurrence paths as other scheduled runs.
#[test]
fn baseline_flakes_rerun_once_and_record_recurrence() {
    let root = tempfile::tempdir().unwrap();
    let mut fixture = Fixture::default();
    let flakes = BTreeMap::from([
        (
            "tests/test_one.py::test_one".into(),
            "plangraph:FLAKE-ONE".into(),
        ),
        ("example::test_two".into(), "plangraph:FLAKE-TWO".into()),
    ]);
    for attempt in [1, 1, 2] {
        fixture.runs[0]["run_attempt"] = json!(attempt);
        let mut created = false;
        let output = scan(
            &mut fixture,
            "example/repo",
            root.path(),
            &flakes,
            false,
            |_| {
                created = true;
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(created, attempt == 2);
        if attempt == 2 {
            assert!(output
                .iter()
                .any(|line| line.starts_with("recurrence: main run 901")));
        }
    }
    assert_eq!(fixture.reruns, [901]);
    assert_eq!(fixture.artifacts_observed, [901, 901, 901]);
}

/// The adapter reuses the exact local incident, retries pending Keeper delivery, and requires a full recovery to close.
#[test]
fn main_freeze_reuses_retries_and_closes_only_verified_baseline_incidents() {
    let root = tempfile::tempdir().unwrap();
    let mut fixture = Fixture::default();
    scan(
        &mut fixture,
        "example/repo",
        root.path(),
        &BTreeMap::new(),
        false,
        |_| Err("Keeper unavailable".into()),
    )
    .unwrap();
    let calls = std::cell::Cell::new(0);
    let closed = std::cell::Cell::new(0);
    let key = super::key("example/repo", 901);
    let mut fx = GhEffects {
        gh: &mut fixture,
        repo: "example/repo".into(),
        dir: root.path(),
        define: |task: &mut Task| {
            assert_eq!(task.key, key);
            assert!(task.excerpt.contains("example::test_two"));
            calls.set(calls.get() + 1);
            Ok(calls.get() == 2)
        },
        close: |_: &str| {
            closed.set(closed.get() + 1);
            Ok(true)
        },
    };
    let diagnosis = Diagnosis {
        tests: vec!["some::other_test".into()],
        ..Diagnosis::default()
    };
    assert_eq!(fx.fix_task_key(901, 4, &diagnosis).unwrap(), key);
    assert_eq!(
        fx.fix_task(901, 4, &diagnosis).unwrap_err(),
        "keeper delivery pending"
    );
    assert_eq!(fx.fix_task(901, 4, &diagnosis).unwrap(), key);
    assert_eq!(fx.fix_task(901, 4, &diagnosis).unwrap(), key);
    assert_eq!(calls.get(), 2);
    assert!(!fx.close_fix_task(&key).unwrap());
    assert_eq!(closed.get(), 0);
    fx.gh.runs[0] = run(901, 2, "success");
    assert!(fx.close_fix_task(&key).unwrap());
    assert_eq!(closed.get(), 1);
    assert!(super::super::load_tasks(&root.path().join("tasks.jsonl"))
        .unwrap()
        .is_empty());
}
