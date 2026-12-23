use super::*;
use serde_json::json;
use std::collections::BTreeMap;

/// One page of the run list, as the forge reports it.
fn run_page(total: usize, rows: &[Value]) -> Value {
    json!({"total_count": total, "workflow_runs": rows})
}

/// A first attempt of a `topic` branch run.
fn tests_run(id: u64, conclusion: &str) -> Value {
    json!({"id":id,"run_attempt":1,"head_sha":"c".repeat(40),
        "head_branch":"topic","head_repository":{"full_name":"fixture/example"},
        "event":"pull_request","display_title":"Tests: fixture","conclusion":conclusion})
}

/// A job row; `history` adds the run and attempt it is read under.
fn job(id: u64, name: &str, conclusion: &str) -> Value {
    json!({"id":id,"name":name,"conclusion":conclusion})
}

/// Newest-first runs, the jobs of each attempt and one log per job.
#[derive(Default)]
struct History {
    runs: Vec<Value>,
    jobs: BTreeMap<(u64, u64), Vec<Value>>,
    logs: BTreeMap<u64, String>,
}

impl History {
    fn attempt(&mut self, run: u64, attempt: u64, mut jobs: Vec<Value>) {
        for row in &mut jobs {
            row["run_id"] = run.into();
            row["run_attempt"] = attempt.into();
        }
        self.jobs.insert((run, attempt), jobs);
    }
}

impl Github for History {
    fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        unreachable!()
    }
    fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        unreachable!()
    }
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        if endpoint.starts_with("actions/workflows/tests.yml/runs?") {
            return Ok(run_page(self.runs.len(), &self.runs));
        }
        let parts: Vec<_> = endpoint.split(['/', '?']).collect();
        let (run, attempt): (u64, u64) = (parts[2].parse().unwrap(), parts[4].parse().unwrap());
        if parts.get(5) == Some(&"jobs") {
            let jobs = &self.jobs[&(run, attempt)];
            return Ok(json!({"total_count": jobs.len(), "jobs": jobs}));
        }
        let mut row = self
            .runs
            .iter()
            .find(|row| row["id"] == run)
            .unwrap()
            .clone();
        row["run_attempt"] = attempt.into();
        row["conclusion"] = "failure".into();
        Ok(row)
    }
    fn log(&mut self, job: u64) -> Result<String, String> {
        Ok(self.logs[&job].clone())
    }
    fn rerun(&mut self, _: u64) -> Result<(), String> {
        unreachable!()
    }
}

/// The open attempts as `(run, attempt, jobs)`.
fn open_jobs(forge: &mut History) -> Vec<(u64, u64, Vec<u64>)> {
    unresolved(forge, "fixture/example", "topic")
        .unwrap()
        .into_iter()
        .map(|(red, _)| (red.run, red.attempt, red.jobs))
        .collect()
}

/// A full page of ignored outcomes cannot hide an older unresolved failure.
#[test]
fn prior_ci_scans_past_an_entire_page_of_cancelled_runs() {
    struct Forge;
    impl Github for Forge {
        fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn value(&mut self, endpoint: &str) -> Result<Value, String> {
            if endpoint.ends_with("per_page=100&page=1") && endpoint.contains("/runs?") {
                let rows: Vec<_> = (101..=200).map(|id| tests_run(id, "cancelled")).collect();
                return Ok(run_page(101, &rows));
            }
            if endpoint.ends_with("per_page=100&page=2") {
                return Ok(run_page(101, &[tests_run(6, "failure")]));
            }
            assert_eq!(
                endpoint,
                "actions/runs/6/attempts/1/jobs?per_page=100&page=1"
            );
            Ok(
                json!({"total_count":1,"jobs":[{"id":80,"run_id":6,"run_attempt":1,"conclusion":"failure"}]}),
            )
        }
        fn log(&mut self, _: u64) -> Result<String, String> {
            unreachable!()
        }
        fn rerun(&mut self, _: u64) -> Result<(), String> {
            unreachable!()
        }
    }
    let open = unresolved(&mut Forge, "fixture/example", "topic").unwrap();
    let (red, _) = open.first().expect("older red run");
    assert_eq!((open.len(), red.run), (1, 6));
    assert_eq!(red.jobs, [80]);
}

/// A passing replay for one candidate cannot admit its sibling or a later attempt.
#[test]
fn fast_checks_require_an_exact_head_receipt_for_the_prior_red() {
    let expected = Receipt {
        version: 2,
        branch: "beta".into(),
        head: "a".repeat(40),
        failed: vec![Red {
            failed_head: "c".repeat(40),
            run: 10,
            attempt: 1,
            jobs: vec![55],
        }],
        checks: Vec::new(),
    };
    let mut passed = expected.clone();
    passed.checks = vec![Replayed {
        platform: Platform::Linux,
        check: replay::Check::Rust("demo::integration module::red".into()),
        passed: true,
    }];
    assert!(require_receipt(&expected, Some(&passed)).is_ok());
    assert!(require_receipt(&expected, Some(&expected)).is_err());
    let mut failed = passed.clone();
    failed.checks[0].passed = false;
    assert!(require_receipt(&expected, Some(&failed)).is_err());
    let mut stale = passed.clone();
    stale.head = "b".repeat(40);
    assert!(require_receipt(&expected, Some(&stale)).is_err());
    assert!(require_receipt(&expected, None).is_err());
    stale = passed.clone();
    stale.failed[0].attempt += 1;
    assert!(require_receipt(&expected, Some(&stale)).is_err());
}

/// Cargo's failure trailer binds a libtest case to its package and integration target.
#[test]
fn fast_checks_prior_red_parses_exact_libtest_target() {
    replay::assert_libtest_replay();
}

/// Failed Windows compile steps carry their original Cargo argv for native execution.
#[test]
fn fast_checks_prior_red_selects_the_failed_windows_step() {
    replay::assert_windows_step();
}

/// An interrupted rerun leaves the previous actionable attempt in force.
#[test]
fn prior_ci_replays_failure_before_interrupted_rerun() {
    struct Forge {
        row: Value,
        failed_jobs: Value,
    }
    impl Github for Forge {
        fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn value(&mut self, endpoint: &str) -> Result<Value, String> {
            if endpoint.starts_with("actions/workflows/") {
                assert!(!endpoint.contains("status=completed"), "{endpoint}");
                let mut green = self.row.clone();
                green["id"] = json!(9);
                green["run_attempt"] = json!(1);
                green["conclusion"] = json!("success");
                return Ok(run_page(2, &[self.row.clone(), green]));
            }
            match endpoint {
                "actions/runs/10/attempts/1" => {
                    let mut previous = self.row.clone();
                    previous["run_attempt"] = json!(1);
                    previous["status"] = json!("completed");
                    previous["conclusion"] = json!("failure");
                    Ok(previous)
                }
                "actions/runs/10/attempts/1/jobs?per_page=100&page=1" => {
                    Ok(self.failed_jobs.clone())
                }
                _ => panic!("unexpected request {endpoint}"),
            }
        }
        fn log(&mut self, _: u64) -> Result<String, String> {
            unreachable!()
        }
        fn rerun(&mut self, _: u64) -> Result<(), String> {
            unreachable!()
        }
    }
    let branch = "land/train-fixture";
    let mut forge = Forge {
        row: json!({"id":10,"run_attempt":2,"head_sha":"c".repeat(40),
            "head_branch":branch,"head_repository":{"full_name":"fixture/example"},
            "event":"pull_request","display_title":"Tests: fixture"}),
        failed_jobs: json!({"total_count":1,
            "jobs":[{"id":80,"run_id":10,"run_attempt":1,"conclusion":"failure"}]}),
    };
    for (status, conclusion) in [
        ("completed", json!("cancelled")),
        ("in_progress", Value::Null),
    ] {
        forge.row["status"] = json!(status);
        forge.row["conclusion"] = conclusion;
        let open = unresolved(&mut forge, "fixture/example", branch).unwrap();
        let [(red, _)] = &open[..] else {
            panic!("one open red");
        };
        assert_eq!((red.run, red.attempt, &red.jobs[..]), (10, 1, &[80][..]));
    }
    forge.row["run_attempt"] = json!(1);
    forge.row["status"] = json!("completed");
    forge.row["conclusion"] = json!("startup_failure");
    forge.failed_jobs = json!({"total_count":0, "jobs":[]});
    let open = unresolved(&mut forge, "fixture/example", branch).unwrap();
    let receipt = receipt(branch, &"a".repeat(40), &open);
    assert_eq!((receipt.failed[0].run, receipt.failed[0].attempt), (10, 1));
    assert!(receipt.failed[0].jobs.is_empty());
    assert!(require_receipt(&receipt, None).is_err());
    assert!(require_receipt(&receipt, Some(&receipt)).is_ok());
}

/// A Linux red and a newer Windows red must both execute and pass on one head before admission.
#[test]
fn independent_red_attempts_require_the_union() {
    let mut forge = History {
        runs: vec![
            tests_run(4, "failure"),
            tests_run(3, "cancelled"),
            tests_run(2, "failure"),
        ],
        ..Default::default()
    };
    let windows = "Rust pg-worker-core tests on Windows";
    forge.attempt(4, 1, vec![job(40, windows, "failure")]);
    forge.attempt(2, 1, vec![job(20, "Rust workspace on Linux", "failure")]);
    forge.logs.insert(
        40,
        "FAIL [ 0.1s] pg-worker-core::native windows::red\n".into(),
    );
    forge
        .logs
        .insert(20, "FAIL [ 0.1s] pg-worker::lease linux::red\n".into());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("receipt");
    let (slug, head) = ("fixture/example", "a".repeat(40));

    for broken in [Some(Platform::Linux), Some(Platform::Windows), None] {
        assert!(require_with(&mut forge, slug, &path, "topic", &head).is_err());
        let mut ran = Vec::new();
        let result = record_with(&mut forge, slug, &path, "topic", &head, |gh, open| {
            replay::run_with(gh, open, directory.path(), &mut |platform, checks| {
                ran.push((platform, checks));
                if broken == Some(platform) {
                    return Err("replay failed".into());
                }
                Ok(())
            })
        });
        assert_eq!(result.is_err(), broken.is_some(), "{result:?}");
        assert_eq!(path.exists(), broken.is_none());
        let selector = |name: &str| BTreeSet::from([replay::Check::Rust(name.into())]);
        let mut expected = vec![(Platform::Linux, selector("pg-worker::lease linux::red"))];
        if broken != Some(Platform::Linux) {
            expected.push((
                Platform::Windows,
                selector("pg-worker-core::native windows::red"),
            ));
        }
        assert_eq!(ran, expected, "{broken:?}");
    }
    require_with(&mut forge, slug, &path, "topic", &head).unwrap();
    assert!(require_with(&mut forge, slug, &path, "topic", &"b".repeat(40)).is_err());

    let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        stored["checks"],
        json!([
            {"platform":"linux","check":{"Rust":"pg-worker::lease linux::red"},"passed":true},
            {"platform":"windows","check":{"Rust":"pg-worker-core::native windows::red"},"passed":true},
        ])
    );
    let old = json!({"branch":"topic","head":head,"failed_head":"c".repeat(40),
        "run":4,"attempt":1,"jobs":[40]});
    assert!(serde_json::from_value::<Receipt>(old).is_err());
}

/// A later success closes exactly the older jobs it ran and passed, never a skipped or absent one.
#[test]
fn partial_rerun_settles_only_proved_jobs() {
    let mut rerun = tests_run(8, "success");
    rerun["run_attempt"] = 2.into();
    let mut forge = History {
        runs: vec![tests_run(9, "success"), rerun, tests_run(7, "failure")],
        ..Default::default()
    };
    let gate = |id| job(id, "ci-gate", "success");
    forge.attempt(
        9,
        1,
        vec![
            gate(90),
            job(91, "lint", "success"),
            job(92, "suite", "skipped"),
        ],
    );
    forge.attempt(8, 2, vec![gate(83), job(84, "shard 1", "success")]);
    forge.attempt(
        8,
        1,
        vec![
            job(80, "ci-gate", "failure"),
            job(81, "shard 1", "failure"),
            job(82, "shard 2", "failure"),
        ],
    );
    forge.attempt(
        7,
        1,
        vec![job(70, "lint", "failure"), job(71, "suite", "failure")],
    );
    assert_eq!(open_jobs(&mut forge), [(8, 1, vec![82]), (7, 1, vec![71])]);

    forge.attempt(
        9,
        1,
        vec![
            gate(90),
            job(91, "lint", "success"),
            job(92, "suite", "success"),
            job(93, "shard 2", "success"),
        ],
    );
    assert_eq!(open_jobs(&mut forge), []);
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
    forge.runs.reverse();
    assert_eq!(open_jobs(&mut forge), [(1, 1, vec![])]);
}
