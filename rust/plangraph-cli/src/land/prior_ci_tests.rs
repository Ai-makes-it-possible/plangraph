use super::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// One page of the run list, as the forge reports it.
fn run_page(total: usize, rows: &[Value]) -> Value {
    json!({"total_count": total, "workflow_runs": rows})
}

/// A first attempt of a `topic` branch run; a higher ID started later.
fn tests_run(id: u64, conclusion: &str) -> Value {
    let started = format!("2026-01-01T{:02}:{:02}:00Z", id / 60, id % 60);
    json!({"id":id,"run_attempt":1,"head_sha":"c".repeat(40),
        "head_branch":"topic","head_repository":{"full_name":"fixture/example"},
        "created_at":started,"run_started_at":started,
        "event":"pull_request","display_title":"Tests: fixture","conclusion":conclusion})
}

/// A job row with its one step; `history` adds the run and attempt it is read under.
fn job(id: u64, name: &str, conclusion: &str) -> Value {
    json!({"id":id,"name":name,"conclusion":conclusion,
        "steps":[{"name":"Tests","conclusion":conclusion}]})
}

/// Newest-first runs, the jobs of each attempt and one log per job.
#[derive(Default)]
struct History {
    runs: Vec<Value>,
    jobs: BTreeMap<(u64, u64), Vec<Value>>,
    logs: BTreeMap<u64, String>,
    failed_logs: BTreeMap<u64, String>,
    statuses: Vec<Value>,
}

impl History {
    fn attempt(&mut self, run: u64, attempt: u64, mut jobs: Vec<Value>) {
        for row in &mut jobs {
            row["run_id"] = run.into();
            row["run_attempt"] = attempt.into();
            row["head_sha"] = "c".repeat(40).into();
        }
        self.jobs.insert((run, attempt), jobs);
    }
}

impl Github for History {
    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        if field.is_none() {
            assert!(endpoint.contains("/statuses?"), "{endpoint}");
            return Ok(self.statuses.clone());
        }
        let parts: Vec<_> = endpoint.split(['/', '?']).collect();
        Ok(self.jobs[&(parts[2].parse().unwrap(), parts[4].parse().unwrap())].clone())
    }
    fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        unreachable!()
    }
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        if endpoint.starts_with("git/commits/") {
            return Ok(json!({"tree":{"sha":"d".repeat(40)}}));
        }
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
        let cancelled = self.jobs[&(run, attempt)]
            .iter()
            .all(|job| job["conclusion"] == "cancelled");
        row["conclusion"] = if cancelled { "cancelled" } else { "failure" }.into();
        Ok(row)
    }
    fn log(&mut self, job: u64) -> Result<String, String> {
        Ok(self.logs[&job].clone())
    }
    fn failed_log(&mut self, _: u64, _: u64, job: u64) -> Result<String, String> {
        self.failed_logs
            .get(&job)
            .cloned()
            .ok_or_else(|| "no failed-step log".into())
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
        version: VERSION,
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
    replay::tests::assert_libtest_replay();
}

/// Failed Windows compile steps carry their original Cargo argv for native execution.
#[test]
fn fast_checks_prior_red_selects_the_failed_windows_step() {
    replay::tests::assert_windows_step();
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
    let mut old = stored.clone();
    old["version"] = json!(2);
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let error = require_with(&mut forge, slug, &path, "topic", &head).unwrap_err();
    assert!(error.contains("has an earlier version"), "{error}");
}

const CASE: &str = "pg-worker-core::executable_fixtures executable_fixtures_use_the_shared_writer";
const DOCS_STEP: &str = "Run if [ -n \"$DOCS_ONLY_BASE\" ]; then";

/// One recorded pair of the item: run, docs job, Linux job, aggregate gate and the two logs.
struct Delivery {
    run: u64,
    attempt: u64,
    head: &'static str,
    jobs: [u64; 3],
    docs: &'static str,
    linux: &'static str,
}

const DELIVERIES: [Delivery; 3] = [
    Delivery {
        run: 52740343833,
        attempt: 2,
        head: "fab850c06e4472e082badd4cb2b04ac3220f9729",
        jobs: [163240510250, 163240510373, 163272506387],
        docs: replay::tests::RECORDED[0].0,
        linux: replay::tests::RECORDED[1].0,
    },
    Delivery {
        run: 52707659686,
        attempt: 1,
        head: "5119b67bbdd486dccfa9990a0f8ad515d73cc43f",
        jobs: [163124946076, 163124946077, 163160025151],
        docs: replay::tests::RECORDED[2].0,
        linux: replay::tests::RECORDED[3].0,
    },
    Delivery {
        run: 52708512421,
        attempt: 2,
        head: "eb4b74fd90c2259cc13500e714eb7d2ca91043d8",
        jobs: [163170388548, 163170388815, 163185390237],
        docs: replay::tests::RECORDED[4].0,
        linux: replay::tests::RECORDED[5].0,
    },
];

const LINUX_STEP: &str = "Affected Rust tests";

/// The attempt of a delivery with the recorded head, job names and failed steps (7, 18 and 6, the
/// others passed); `linux` replaces the output of the Linux step.
fn delivery(delivery: &Delivery, linux: &str) -> History {
    let [docs, rust, gate] = delivery.jobs;
    let steps = |number: u64, name: &str, conclusion: &str| {
        json!([
            {"number":1,"name":"Set up job","conclusion":"success"},
            {"number":number,"name":name,"conclusion":conclusion},
        ])
    };
    let row = |id: u64, name: &str, steps: Value, conclusion: &str| json!({"id":id,"name":name,"conclusion":conclusion,"steps":steps});
    let mut forge = History {
        runs: vec![tests_run(delivery.run, "failure")],
        ..Default::default()
    };
    forge.runs[0]["head_sha"] = delivery.head.into();
    forge.runs[0]["run_attempt"] = delivery.attempt.into();
    let names = [
        "Changelog fragment and docs",
        "Rust workspace on Linux: fmt, clippy, tests",
        "ci-gate",
    ];
    if delivery.attempt == 2 {
        // the first attempt was cancelled before it ran any step
        let rows = names
            .iter()
            .zip(1..)
            .map(|(name, id)| row(id, name, steps(1, "Set up job", "cancelled"), "cancelled"))
            .collect();
        forge.attempt(delivery.run, 1, rows);
    }
    forge.attempt(
        delivery.run,
        delivery.attempt,
        vec![
            row(docs, names[0], steps(7, DOCS_STEP, "failure"), "failure"),
            row(rust, names[1], steps(18, LINUX_STEP, "failure"), "failure"),
            row(gate, names[2], steps(6, "Gate", "failure"), "failure"),
        ],
    );
    for job in forge
        .jobs
        .get_mut(&(delivery.run, delivery.attempt))
        .unwrap()
    {
        job["head_sha"] = delivery.head.into();
    }
    forge
        .logs
        .insert(docs, replay::tests::in_step(delivery.docs, DOCS_STEP));
    forge
        .logs
        .insert(rust, replay::tests::in_step(linux, LINUX_STEP));
    forge.logs.insert(gate, String::new());
    forge
}

type Ran = Vec<(Platform, BTreeSet<replay::Check>)>;

/// Record the replay of `forge` on the receipt at `path`: what the runner was asked for, the
/// result and the stored receipt (null when none was written).
fn replay_of(forge: &mut History, path: &std::path::Path) -> (Ran, Result<(), String>, Value) {
    let scratch = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let mut ran = Vec::new();
    let result = record_with(
        forge,
        "fixture/example",
        path,
        "topic",
        &head,
        |gh, open| {
            replay::run_with(gh, open, scratch.path(), &mut |platform, checks| {
                ran.push((platform, checks));
                Ok(())
            })
        },
    );
    let stored = std::fs::read(path)
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .unwrap_or(Value::Null);
    (ran, result.map(|_| ()), stored)
}

/// Each recorded pair of jobs, whichever order its hint has, replays the one case once and the
/// receipt keeps all three failed jobs.
#[test]
fn paired_job_replay_keeps_both_jobs() {
    for delivery in &DELIVERIES {
        let mut forge = delivery_history(delivery);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("receipt");
        let (ran, result, stored) = replay_of(&mut forge, &path);
        result.unwrap();
        assert_eq!(
            ran,
            [(
                Platform::Linux,
                BTreeSet::from([replay::Check::Rust(CASE.into())])
            )]
        );
        assert_eq!(stored["failed"][0]["jobs"], json!(delivery.jobs));
        assert_eq!(stored["checks"].as_array().map(Vec::len), Some(1));
        // the stored receipt is good for its own head and for no other
        let slug = "fixture/example";
        require_with(&mut forge, slug, &path, "topic", &"a".repeat(40)).unwrap();
        assert!(require_with(&mut forge, slug, &path, "topic", &"b".repeat(40)).is_err());
    }
}

fn delivery_history(recorded: &Delivery) -> History {
    delivery(recorded, recorded.linux)
}

/// A job whose log is not exactly the recorded shape runs nothing and leaves no receipt.
#[test]
fn incomplete_replay_runs_nothing() {
    let recorded = &DELIVERIES[0];
    let early = recorded.docs;
    let hint = early.lines().nth(1).unwrap();
    let bad = [
        // truncated: the case without its summary or its hint
        early.lines().take(1).chain(early.lines().skip(2).take(1)).collect::<Vec<_>>().join("\n"),
        // conflicting: a second hint for one target
        format!("{early}{hint}\n"),
        // wrong binary: the hint names another program than the running one
        early.replace("tests/executable_fixtures.rs", "tests/other.rs"),
        // a compile error of a second command
        format!("{early}error[E0432]: unresolved import `x`\nerror: could not compile `demo` (lib) due to 1 previous error\n"),
        // a killed program
        format!("{early}Caused by:\n  process didn't exit successfully: `x` (signal: 9, SIGKILL: kill)\n"),
    ];
    for log in bad {
        let mut forge = delivery(recorded, &log);
        let directory = tempfile::tempdir().unwrap();
        let (ran, result, stored) = replay_of(&mut forge, &directory.path().join("receipt"));
        // what the general reader names is replayed as before; the rest is refused
        let named = replay::tests::named_log(&replay::tests::in_step(&log, LINUX_STEP));
        assert_eq!(result.is_err(), named.is_empty(), "{log}");
        if named.is_empty() {
            assert!(ran.is_empty() && stored.is_null(), "{log}");
        }
    }
    // a second failed step in the Linux job names nothing either
    let mut forge = delivery_history(recorded);
    forge
        .jobs
        .get_mut(&(recorded.run, recorded.attempt))
        .unwrap()[1]["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"Contract","conclusion":"failure"}));
    let directory = tempfile::tempdir().unwrap();
    let (ran, result, _) = replay_of(&mut forge, &directory.path().join("receipt"));
    assert!(result.is_err() && ran.is_empty());
    // the unchanged delivery is the control
    let mut control = delivery_history(recorded);
    assert!(replay_of(&mut control, &directory.path().join("control"))
        .1
        .is_ok());
}

/// The two recorded service failures are read as before: the two cases of one program and the
/// nested nextest failure name what the general reader names, and the early-hint reader adds
/// nothing to either.
#[test]
fn service_replay_requires_both_target_identities() {
    let service = [
        include_str!("prior_ci/fixtures/service-libtest.log"),
        include_str!("prior_ci/fixtures/service-nextest.log"),
    ];
    // the libtest parent with its echoed child summaries names nothing, as on main; the nested
    // nextest failure names the one case of the moved program
    let expected = [
        BTreeSet::new(),
        BTreeSet::from([replay::Check::Rust(
            "plangraph-cli::keeper_storage_schema connected_keeper_sockets_have_the_kernel_send_timeout".into(),
        )]),
    ];
    for (log, expected) in service.into_iter().zip(expected) {
        assert_eq!(replay::tests::select_in(log, "Step"), expected, "{log}");
    }
}

/// A full log that cannot attribute its lines to a step falls back to the pinned failed-step
/// output; a failed step whose name another step shares is never read.
#[test]
fn step_attribution_falls_back_and_refuses_ambiguous_names() {
    let recorded = &DELIVERIES[0];
    let directory = tempfile::tempdir().unwrap();
    let mut forge = delivery_history(recorded);
    let [docs, rust, _] = recorded.jobs;
    for (job, step, log) in [
        (docs, DOCS_STEP, recorded.docs),
        (rust, LINUX_STEP, recorded.linux),
    ] {
        forge
            .logs
            .insert(job, "2026-12-30T11:57:41.6636063Z unattributed\n".into());
        forge
            .failed_logs
            .insert(job, replay::tests::in_step(log, step));
    }
    let (ran, result, stored) = replay_of(&mut forge, &directory.path().join("fallback"));
    result.unwrap();
    assert_eq!(ran.len(), 1);
    assert_eq!(stored["failed"][0]["jobs"], json!(recorded.jobs));
    // the unattributed log alone proves nothing
    forge.failed_logs.clear();
    let (ran, result, stored) = replay_of(&mut forge, &directory.path().join("none"));
    assert!(result.is_err() && ran.is_empty() && stored.is_null());
    // a second step with the failed docs step's name makes its early hint ambiguous
    let mut forge = delivery_history(recorded);
    forge
        .jobs
        .get_mut(&(recorded.run, recorded.attempt))
        .unwrap()[0]["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!({"number":19,"name":DOCS_STEP,"conclusion":"success"}));
    let (ran, result, stored) = replay_of(&mut forge, &directory.path().join("twin"));
    assert!(result.is_err() && ran.is_empty() && stored.is_null());
}

/// The historical service red (#1868, run 52703056411) is refused end to end: its libtest log
/// names no case, so nothing runs and no receipt is stored.
#[test]
fn service_red_records_no_receipt() {
    let mut forge = History {
        runs: vec![tests_run(52703056411, "failure")],
        ..Default::default()
    };
    forge.runs[0]["head_sha"] = "7e98f806dccc2e939a144f2a159bbd442a64c69c".into();
    let steps = |number: u64, name: &str| {
        json!([
            {"number":1,"name":"Set up job","conclusion":"success"},
            {"number":number,"name":name,"conclusion":"failure"},
        ])
    };
    let row = |id: u64, name: &str, steps: Value| json!({"id":id,"name":name,"conclusion":"failure","steps":steps});
    forge.attempt(
        52703056411,
        1,
        vec![
            row(
                163110395835,
                "Rust workspace on Linux: fmt, clippy, tests",
                steps(18, LINUX_STEP),
            ),
            row(163138613239, "ci-gate", steps(6, "Gate")),
        ],
    );
    forge.logs.insert(
        163110395835,
        replay::tests::in_step(
            include_str!("prior_ci/fixtures/service-libtest.log"),
            LINUX_STEP,
        ),
    );
    forge.logs.insert(163138613239, String::new());
    let directory = tempfile::tempdir().unwrap();
    let (ran, result, stored) = replay_of(&mut forge, &directory.path().join("receipt"));
    assert!(
        result.is_err() && ran.is_empty() && stored.is_null(),
        "{result:?}"
    );
}

#[path = "prior_ci/coverage_tests.rs"]
mod coverage;
