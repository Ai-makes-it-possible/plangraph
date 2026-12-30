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
        "steps":[{"number":1,"name":"Tests","conclusion":conclusion}]})
}

/// Newest-first runs, the jobs of each attempt and one log per job.
#[derive(Default)]
struct History {
    runs: Vec<Value>,
    jobs: BTreeMap<(u64, u64), Vec<Value>>,
    logs: BTreeMap<u64, String>,
    attempts: BTreeMap<(u64, u64), Value>,
    failed_logs: BTreeMap<(u64, u64, u64), String>,
    statuses: Vec<Value>,
}

impl History {
    /// Stamp fixtures with the job identity of the attempt endpoint.
    fn attempt(&mut self, run: u64, attempt: u64, mut jobs: Vec<Value>) {
        let head = self
            .runs
            .iter()
            .find(|row| row["id"] == run)
            .map_or_else(|| json!("c".repeat(40)), |row| row["head_sha"].clone());
        for row in &mut jobs {
            row["run_id"] = run.into();
            row["run_attempt"] = attempt.into();
            row["head_sha"] = head.clone();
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
        if let Some(row) = self.attempts.get(&(run, attempt)) {
            return Ok(row.clone());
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
        let log = self.logs.get(&job).ok_or("fixture full log unavailable")?;
        if self.failed_logs.keys().any(|&(_, _, id)| id == job) {
            return Ok(log.clone());
        }
        let content: String = log
            .lines()
            .map(|line| format!("2026-01-01T00:00:00Z {line}\n"))
            .collect();
        Ok(format!(
            "2026-01-01T00:00:00Z ##[group]Tests\n{content}2026-01-01T00:00:01Z ##[endgroup]\n"
        ))
    }
    fn failed_log(&mut self, run: u64, attempt: u64, job: u64) -> Result<String, String> {
        self.failed_logs
            .get(&(run, attempt, job))
            .cloned()
            .ok_or_else(|| "fixture failed-step log unavailable".into())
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

#[path = "prior_ci/coverage_tests.rs"]
mod coverage;

const DOCS: &str = "Changelog fragment and docs";
const DOCS_STEP: &str = r#"Run if [ -n "$DOCS_ONLY_BASE" ]; then"#;
const LINUX: &str = "Rust workspace on Linux: fmt, clippy, tests";
const LINUX_STEP: &str = "Affected Rust tests";
const WINDOWS: &str = "Rust pg-worker-core tests on Windows";
const SLUG: &str = "fixture/example";

const PAIRS: [(u64, u64, &str, [u64; 3]); 3] = [
    (
        52740343833,
        2,
        "fab850c06e4472e082badd4cb2b04ac3220f9729",
        [163240510250, 163240510373, 163272506387],
    ),
    (
        52707659686,
        1,
        "5119b67bbdd486dccfa9990a0f8ad515d73cc43f",
        [163124946076, 163124946077, 163160025151],
    ),
    (
        52708512421,
        2,
        "eb4b74fd90c2259cc13500e714eb7d2ca91043d8",
        [163170388548, 163170388815, 163185390237],
    ),
];

/// A complete attempt inventory, with successful controls preceding the failed step.
fn job_at(id: u64, name: &str, number: u64, step: &str) -> Value {
    let mut row = job(id, name, "failure");
    let mut steps: Vec<_> = (1..number)
        .map(|number| json!({"number":number,"name":format!("Control {number}"),"conclusion":"success"}))
        .collect();
    steps.push(json!({"number":number,"name":step,"conclusion":"failure"}));
    row["steps"] = json!(steps);
    row
}

/// Prefix every runner record as the pinned failed-step endpoint does.
fn prefixed(job: &str, step: &str, log: &str) -> String {
    log.lines()
        .map(|line| {
            if line.as_bytes().get(10) == Some(&b'T') && line.starts_with("2026-") {
                format!("{job}\t{step}\t{line}\n")
            } else {
                format!("{job}\t{step}\t2026-12-30T08:01:00Z {line}\n")
            }
        })
        .collect()
}

/// Put the latest attempt under its historical head and mark earlier cancelled attempts.
fn historical(run: u64, attempt: u64, sha: &str, jobs: Vec<Value>) -> History {
    let mut row = tests_run(run, "failure");
    row["run_attempt"] = attempt.into();
    row["head_sha"] = sha.into();
    row["status"] = "completed".into();
    row["created_at"] = "2026-12-30T08:00:00Z".into();
    row["run_started_at"] = "2026-12-30T08:01:00Z".into();
    let mut forge = History {
        runs: vec![row.clone()],
        ..Default::default()
    };
    for prior in 1..attempt {
        row["run_attempt"] = prior.into();
        row["conclusion"] = "cancelled".into();
        forge.attempts.insert((run, prior), row.clone());
    }
    forge.attempt(run, attempt, jobs);
    forge
}

/// Attach the independent docs and Linux responses and leave the full log unscoped.
fn paired(index: usize, windows: bool) -> History {
    use replay::tests::CARGO_LOGS;
    let (run, attempt, sha, [docs_id, linux_id, gate_id]) = PAIRS[index];
    let mut jobs = vec![
        job_at(docs_id, DOCS, 7, DOCS_STEP),
        job_at(linux_id, LINUX, 18, LINUX_STEP),
        job_at(gate_id, "ci-gate", 6, "Gate"),
    ];
    if windows {
        jobs.extend([
            job_at(81, WINDOWS, 1, "Tests"),
            job_at(82, WINDOWS, 1, "Tests"),
        ]);
    }
    let mut forge = historical(run, attempt, sha, jobs);
    for (id, job, step, log) in [
        (docs_id, DOCS, DOCS_STEP, CARGO_LOGS[2 * index]),
        (linux_id, LINUX, LINUX_STEP, CARGO_LOGS[2 * index + 1]),
    ] {
        forge.logs.insert(id, "2026-12-30T08:00:00Z\n".into());
        forge
            .failed_logs
            .insert((run, attempt, id), prefixed(job, step, log));
    }
    if windows {
        for id in [81, 82] {
            let log = format!(
                "2026-12-30T08:01:00Z        FAIL [ 0.012s] {}\n",
                replay::tests::SHARED_WRITER
            );
            forge
                .failed_logs
                .insert((run, attempt, id), prefixed(WINDOWS, "Tests", &log));
        }
    }
    forge
}

/// Exercise the complete replay and retain the checks sent to each platform runner.
fn recording(
    forge: &mut History,
    directory: &Path,
    runner: &mut dyn FnMut(Platform, BTreeSet<replay::Check>) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    record_with(
        forge,
        SLUG,
        &directory.join("receipt"),
        "topic",
        &"a".repeat(40),
        |gh, open| replay::run_with(gh, open, directory, runner),
    )
}

/// Both failed jobs remain bound to their attempt even if each platform runs one selector.
#[test]
fn paired_job_replay_keeps_both_jobs() {
    let mut failures = Vec::new();
    for (index, (run, attempt, sha, ids)) in PAIRS.into_iter().enumerate() {
        let mut forge = paired(index, false);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("receipt");
        let mut calls = Vec::new();
        let result = recording(&mut forge, dir.path(), &mut |platform, checks| {
            calls.push((platform, checks));
            Ok(())
        });
        if let Err(error) = result {
            assert!(calls.is_empty());
            assert!(!path.exists());
            failures.push((run, error));
            continue;
        }
        let selector = replay::tests::SHARED_WRITER;
        assert_eq!(
            calls,
            [(
                Platform::Linux,
                BTreeSet::from([replay::Check::Rust(selector.into())])
            )]
        );
        let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            stored["failed"],
            json!([{"run":run,"attempt":attempt,"failed_head":sha,"jobs":ids}])
        );
        assert_eq!(
            stored["checks"],
            json!([{"platform":"linux","check":{"Rust":selector},"passed":true}])
        );
        let head = "a".repeat(40);
        require_with(&mut forge, SLUG, &path, "topic", &head).unwrap();
        assert!(require_with(&mut forge, SLUG, &path, "topic", &"b".repeat(40)).is_err());
        forge.runs[0]["head_branch"] = "sibling".into();
        for row in forge.attempts.values_mut() {
            row["head_branch"] = "sibling".into();
        }
        let error = require_with(&mut forge, SLUG, &path, "sibling", &head).unwrap_err();
        assert!(error.contains("--branch sibling"), "{error}");
        forge.runs[0]["head_branch"] = "topic".into();
        for row in forge.attempts.values_mut() {
            row["head_branch"] = "topic".into();
        }
        forge.jobs.get_mut(&(run, attempt)).unwrap().pop();
        assert!(require_with(&mut forge, SLUG, &path, "topic", &head).is_err());
    }
    assert!(failures.is_empty(), "paired replay refused: {failures:?}");

    let mut calls = Vec::new();
    let dir = tempfile::tempdir().unwrap();
    recording(&mut paired(0, true), dir.path(), &mut |platform, checks| {
        calls.push((platform, checks));
        Ok(())
    })
    .unwrap();
    let expected = BTreeSet::from([replay::Check::Rust(replay::tests::SHARED_WRITER.into())]);
    assert_eq!(
        calls,
        [
            (Platform::Linux, expected.clone()),
            (Platform::Windows, expected)
        ]
    );
}

/// Every malformed job blocks the whole selection, including the otherwise good sibling.
#[test]
fn incomplete_replay_runs_nothing() {
    use replay::tests::CARGO_LOGS;
    let (run, attempt, _, [docs_id, linux_id, gate_id]) = PAIRS[0];
    let original = CARGO_LOGS[0];
    let lines: Vec<_> = original.lines().collect();
    let [running, hint, failed, summary] = lines.as_slice() else {
        unreachable!()
    };
    let final_list = |lines: &str| format!("{original}error: 1 target failed:\n{lines}");
    let entry = "    `-p pg-worker-core --test executable_fixtures`\n";
    let cases = [
        ("missing hint", format!("{running}\n{failed}\n{summary}\n")),
        ("missing summary", format!("{running}\n{hint}\n{failed}\n")),
        ("truncated", format!("{original}[log truncated at cap]\n")),
        ("duplicate hint", format!("{original}{hint}\n")),
        ("duplicate group", format!("{original}{failed}\n{summary}\n")),
        ("interleaved", format!("{running}\n{hint}\n{running}\n{failed}\n{summary}\n")),
        ("no Running for early hint", format!("{hint}\n{failed}\n{summary}\n")),
        ("wrong kind", original.replace("--test executable_fixtures", "--bin executable_fixtures")),
        ("wrong binary", original.replace("out/executable_fixtures", "out/other")),
        ("wrong package", original.replace("-p pg-worker-core", "-p another")),
        ("wrong count", original.replace("1 failed;", "2 failed;")),
        ("unknown flag", original.replace("--test ", "--quiet --test ")),
        ("duplicate package", original.replace("--test ", "-p pg-worker-core --test ")),
        ("conflicting kinds", original.replace("--test ", "--lib --test ")),
        ("missing value", original.replace("-p pg-worker-core", "-p")),
        ("extra word", original.replace("executable_fixtures`", "executable_fixtures junk`")),
        ("invalid selector", original.replace("use_the_shared_writer ...", "use_the_shared_writer; ...")),
        ("wrong list", final_list(&entry.replace("executable_fixtures", "other"))),
        ("missing list entry", final_list("")),
        ("surplus list entry", final_list(&format!("{entry}    `-p pg-worker-core --test other`\n"))),
        ("duplicate list entry", final_list(&format!("{entry}{entry}")).replace("1 target failed", "2 targets failed")),
        ("cross-invocation list", format!("{original}    Finished `test` profile\nerror: 1 target failed:\n{entry}")),
        ("ambiguous child summaries", format!("{running}\n{hint}\n{failed}\n{summary}\n{failed}\n{summary}\n")),
        ("unexplained nextest summary", format!("{original}     Summary [ 0.10s] 1 test run: 0 passed, 1 failed, 0 skipped\n        FAIL [ 0.10s] demo::setup one\n")),
    ];
    let assert_refusal = |label: &str, mut forge, id| {
        let dir = tempfile::tempdir().unwrap();
        let mut calls = 0;
        let error = recording(&mut forge, dir.path(), &mut |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
        assert!(
            error.contains(&format!("run {run} job {id}")),
            "{label}: {error}"
        );
        assert_eq!(calls, 0, "{label}: {error}");
        assert!(!dir.path().join("receipt").exists(), "{label}: {error}");
    };
    for (label, log) in cases {
        let mut forge = paired(0, false);
        // The Linux sibling retains its complete late-hint evidence.
        forge
            .failed_logs
            .insert((run, attempt, docs_id), prefixed(DOCS, DOCS_STEP, &log));
        assert_refusal(label, forge, docs_id);
    }
    for (label, log) in [
        (
            "cross step",
            format!(
                "{}{}",
                prefixed(DOCS, DOCS_STEP, &format!("{running}\n{hint}\n")),
                prefixed(DOCS, "Control 6", &format!("{failed}\n{summary}\n"))
            ),
        ),
        (
            "mixed job",
            format!(
                "{}{}",
                prefixed(DOCS, DOCS_STEP, original),
                prefixed(LINUX, DOCS_STEP, &format!("{hint}\n"))
            ),
        ),
        ("wrong job", prefixed(LINUX, DOCS_STEP, original)),
        ("empty", prefixed(DOCS, DOCS_STEP, "")),
        ("timestamp only", original.to_owned()),
    ] {
        let mut forge = paired(0, false);
        forge.failed_logs.insert((run, attempt, docs_id), log);
        assert_refusal(label, forge, docs_id);
    }
    let mut forge = paired(0, false);
    forge.failed_logs.remove(&(run, attempt, docs_id));
    forge.logs.remove(&docs_id);
    assert_refusal("retrieval error", forge, docs_id);
    for (id, step, conclusion) in [
        (linux_id, "Second", json!("failure")),
        (linux_id, "Second", json!("cancelled")),
        (gate_id, "Post", json!("cancelled")),
        (gate_id, "Post", Value::Null),
    ] {
        let mut forge = paired(0, false);
        let row = forge
            .jobs
            .get_mut(&(run, attempt))
            .unwrap()
            .iter_mut()
            .find(|row| row["id"] == id)
            .unwrap();
        let steps = row["steps"].as_array_mut().unwrap();
        steps.push(json!({"number":steps.len()+1, "name":step, "conclusion":conclusion}));
        assert_refusal(step, forge, id);
    }
    let mut forge = paired(0, false);
    forge.jobs.get_mut(&(run, attempt)).unwrap()[2]["steps"]
        .as_array_mut()
        .unwrap()
        .remove(4);
    assert_refusal("missing Gate step row", forge, gate_id);
    let mut forge = paired(0, false);
    forge.jobs.get_mut(&(run, attempt)).unwrap()[2]["steps"][5]["name"] =
        json!("Independent gate command");
    assert_refusal("independent Gate failure", forge, gate_id);
    let mut forge = paired(0, true);
    forge.failed_logs.insert(
        (run, attempt, 81),
        prefixed(WINDOWS, "Tests", &format!("{original}{hint}\n")),
    );
    assert_refusal("ambiguous Windows test evidence", forge, 81);
}

/// Exit status and the runner's own PASS both gate publication through record_with.
#[test]
fn execution_requires_an_exact_pass_before_publishing() {
    let selector = replay::tests::SHARED_WRITER;
    let pass = format!("        PASS [  0.012s] {selector}\n");
    let ignored = pass.replacen("PASS", "SKIP", 1);
    let wrong = pass.replace("executable_fixtures ", "other ");
    let child = format!("  stdout ───\n{pass}────────────\n");
    for (code, report, succeeds) in [
        (0, "", false),
        (0, ignored.as_str(), false),
        (0, wrong.as_str(), false),
        (0, child.as_str(), false),
        (1, pass.as_str(), false),
        (0, pass.as_str(), true),
    ] {
        let mut forge = paired(0, false);
        let dir = tempfile::tempdir().unwrap();
        replay::tests::fixture_manifest(dir.path(), "pg-worker-core");
        let result = recording(&mut forge, dir.path(), &mut |_, checks| {
            replay::tests::fixture_execute(dir.path(), checks, |_, _| (code, report.into()))
        });
        assert_eq!(result.is_ok(), succeeds, "{code}: {report} {result:?}");
        assert_eq!(
            dir.path().join("receipt").exists(),
            succeeds,
            "{code}: {report}"
        );
    }
}

/// The historical socket name under the old binary cannot prove the moved service case.
#[test]
fn service_replay_requires_both_target_identities() {
    let dsn = "every_keeper_postgres_connector_preserves_dsn_override";
    let socket = "connected_keeper_sockets_have_the_kernel_send_timeout";
    let old = "plangraph-cli::keeper_pg_send_timeout";
    let storage = "plangraph-cli::keeper_storage_schema";
    let historical_log = format!(concat!(
        "     Running tests/keeper_pg_send_timeout.rs (target/debug/deps/keeper_pg_send_timeout-abcdef)\n",
        "running 2 tests\n",
        "test {dsn} ... FAILED\n",
        "test {socket} ... FAILED\n",
        "\nfailures:\n\n",
        "---- {dsn} stdout ----\n",
        "running 1 test\ntest {dsn} ... FAILED\n",
        "test result: FAILED. 0 passed; 1 failed; 0 ignored\n",
        "---- {socket} stdout ----\n",
        "running 1 test\ntest {socket} ... FAILED\n",
        "test result: FAILED. 0 passed; 1 failed; 0 ignored\n",
        "\nfailures:\n    {dsn}\n    {socket}\n\n",
        "test result: FAILED. 0 passed; 2 failed; 0 ignored\n",
        "error: test failed, to rerun pass `-p plangraph-cli --test keeper_pg_send_timeout`\n",
    ), dsn=dsn, socket=socket);
    let mut forge = historical(
        52703056411,
        1,
        "7e98f806dccc2e939a144f2a159bbd442a64c69c",
        vec![
            job_at(163110395835, LINUX, 18, LINUX_STEP),
            job_at(163138613239, "ci-gate", 6, "Gate"),
        ],
    );
    forge.failed_logs.insert(
        (52703056411, 1, 163110395835),
        prefixed(LINUX, LINUX_STEP, &historical_log),
    );
    let service = "Build PostgreSQL integration fixtures";
    let service_step = "Keeper integration fixture on PostgreSQL";
    let service_log = format!(
        concat!(
            "        FAIL [ 0.10s] {storage} {socket}\n",
            "  stdout ───\n",
            "test {socket} ... FAILED\n",
            "test result: FAILED. 0 passed; 1 failed; 0 ignored\n",
            "        FAIL [ 0.10s] {old} {dsn}\n",
            "────────────\n",
            "     Summary [ 0.10s] 1 test run: 0 passed, 1 failed, 0 skipped\n",
            "        FAIL [ 0.10s] {storage} {socket}\n",
        ),
        storage = storage,
        socket = socket,
        old = old,
        dsn = dsn
    );
    let mut hosted = historical(
        52733677666,
        2,
        "fd95ca62b4ea3fb13e0af336fd41c1880de8bf46",
        vec![
            job_at(163219548779, service, 17, service_step),
            job_at(163251800688, "ci-gate", 6, "Gate"),
        ],
    );
    hosted.failed_logs.insert(
        (52733677666, 2, 163219548779),
        prefixed(service, service_step, &service_log),
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("receipt");
    replay::tests::fixture_manifest(directory.path(), "plangraph-cli");
    let exact = |binary, case| replay::Check::Rust(format!("{binary} {case}"));
    let mut historical_checks = BTreeSet::new();
    let error = recording(&mut forge, directory.path(), &mut |_, checks| {
        historical_checks.clone_from(&checks);
        replay::tests::fixture_execute(directory.path(), checks, |_, filter| {
            let output = if filter.ends_with(&format!("test(={dsn})")) {
                format!("        PASS [ 0.10s] {old} {dsn}\n")
            } else {
                format!("        PASS [ 0.10s] {storage} {socket}\n")
            };
            (0, output)
        })
    })
    .unwrap_err();
    assert_eq!(
        historical_checks,
        BTreeSet::from([exact(old, dsn), exact(old, socket)])
    );
    assert!(error.contains("did not report a passing test"), "{error}");
    assert!(!path.exists());
    let mut service_checks = BTreeSet::new();
    let error = recording(&mut hosted, directory.path(), &mut |_, checks| {
        service_checks.clone_from(&checks);
        replay::tests::fixture_execute(directory.path(), checks, |_, _| {
            (0, format!("        PASS [ 0.10s] {old} {socket}\n"))
        })
    })
    .unwrap_err();
    assert_eq!(service_checks, BTreeSet::from([exact(storage, socket)]));
    assert!(error.contains("did not report a passing test"), "{error}");
    assert!(!path.exists());

    let (run, attempt, id) = (52733677666, 2, 163219548779);
    for log in [
        service_log.replace("────────────\n", ""),
        service_log.lines().skip(1).collect::<Vec<_>>().join("\n") + "\n",
    ] {
        hosted
            .failed_logs
            .insert((run, attempt, id), prefixed(service, service_step, &log));
        let error = recording(&mut hosted, directory.path(), &mut |_, _| {
            panic!("ambiguous service evidence must block before execution");
        })
        .unwrap_err();
        assert!(error.contains(&format!("run {run} job {id}")), "{error}");
        assert!(!path.exists());
    }
}
