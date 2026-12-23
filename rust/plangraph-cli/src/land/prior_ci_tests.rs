use super::*;
use serde_json::json;

/// A full page of ignored outcomes cannot hide an older unresolved failure.
#[test]
fn prior_ci_scans_past_an_entire_page_of_cancelled_runs() {
    struct Forge;
    impl Github for Forge {
        fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
            let mut runs = self.page(endpoint, field)?;
            let mut red = runs[0].clone();
            red["id"] = 6.into();
            red["conclusion"] = "failure".into();
            runs.push(red);
            Ok(runs)
        }
        fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            Ok(vec![
                json!({"id":7,"run_attempt":1,"head_sha":"c".repeat(40),
                "head_branch":"land/train-fixture","head_repository":{"full_name":"fixture/example"},
                "event":"pull_request","display_title":"Tests: fixture","conclusion":"cancelled"});
                100
            ])
        }
        fn value(&mut self, endpoint: &str) -> Result<Value, String> {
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
    let open = unresolved(&mut Forge, "fixture/example", "land/train-fixture").unwrap();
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
    };
    let mut stale = expected.clone();
    stale.head = "b".repeat(40);
    assert!(require_receipt(&expected, Some(&expected)).is_ok());
    assert!(require_receipt(&expected, Some(&stale)).is_err());
    assert!(require_receipt(&expected, None).is_err());
    stale = expected.clone();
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
        fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            assert!(!endpoint.contains("status=completed"), "{endpoint}");
            let mut green = self.row.clone();
            green["id"] = json!(9);
            green["run_attempt"] = json!(1);
            green["conclusion"] = json!("success");
            Ok(vec![self.row.clone(), green])
        }
        fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn value(&mut self, endpoint: &str) -> Result<Value, String> {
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

/// Two red runs stay open together; a success closes only what is older than it.
#[test]
fn independent_red_attempts_require_the_union() {
    struct Forge(Vec<(u64, &'static str)>);
    impl Github for Forge {
        fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            Ok(self
                .0
                .iter()
                .map(|(id, conclusion)| {
                    json!({"id":id,"run_attempt":1,"head_sha":"c".repeat(40),
                        "head_branch":"topic","head_repository":{"full_name":"fixture/example"},
                        "event":"pull_request","display_title":"Tests: fixture",
                        "conclusion":conclusion})
                })
                .collect())
        }
        fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!()
        }
        fn value(&mut self, endpoint: &str) -> Result<Value, String> {
            let id: u64 = endpoint.split('/').nth(2).unwrap().parse().unwrap();
            Ok(json!({"total_count":1,"jobs":[
                {"id":id * 10,"run_id":id,"run_attempt":1,"conclusion":"failure"}]}))
        }
        fn log(&mut self, _: u64) -> Result<String, String> {
            unreachable!()
        }
        fn rerun(&mut self, _: u64) -> Result<(), String> {
            unreachable!()
        }
    }
    let mut forge = Forge(vec![
        (4, "failure"),
        (3, "cancelled"),
        (2, "failure"),
        (1, "success"),
        (0, "failure"),
    ]);
    let head = "a".repeat(40);
    let open = unresolved(&mut forge, "fixture/example", "topic").unwrap();
    let both = receipt("topic", &head, &open);
    assert_eq!(attempts(&both), "4 attempt 1, 2 attempt 1");
    for red in &both.failed {
        let mut alone = both.clone();
        alone.failed = vec![red.clone()];
        assert!(require_receipt(&both, Some(&alone)).is_err());
    }
    let old = json!({"branch":"topic","head":head,"failed_head":"c".repeat(40),
        "run":4,"attempt":1,"jobs":[40]});
    assert!(serde_json::from_value::<Receipt>(old).is_err());
}
