//! A main push that relies on a merge-group run reads green from its skipped jobs.
use super::super::main_gh::{matrix_from_toml, MATRIX};
use super::super::main_state::{evaluate, Attempt, Job, Run, State};
use pg_worker_core::ci_base_policy::PUBLISHER;
use saphyr::{LoadableYamlNode, Yaml};

const ALWAYS_RUN: [&str; 7] = [
    "select",
    "base-policy",
    "scrub",
    "file-size",
    "new-code-lang",
    "changelog-docs",
    "ci-gate",
];

/// The jobs GitHub lists for a push whose selection is empty, under the workflow's own job names.
fn skipped_push_jobs() -> Vec<Job> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(".github/workflows/tests.yml")).unwrap();
    let documents = Yaml::load_from_str(&text).unwrap();
    let workflow = documents[0]
        .as_mapping_get("jobs")
        .and_then(Yaml::as_mapping);
    let jobs: Vec<_> = workflow
        .unwrap()
        .iter()
        .map(|(id, job)| (id.as_str().unwrap(), job))
        .filter(|(id, _)| *id != "ci-gate")
        .map(|(id, job)| {
            let name = job.as_mapping_get("name").and_then(Yaml::as_str);
            let ran = ALWAYS_RUN.contains(&id);
            job_of(name.unwrap_or(id), if ran { "success" } else { "skipped" })
        })
        .chain([job_of("ci-gate", "success")])
        .collect();
    assert!(
        jobs.iter()
            .any(|job| job.name.contains("${{") && job.conclusion.as_deref() == Some("skipped")),
        "no matrix template among {jobs:?}"
    );
    jobs
}

fn job_of(name: &str, conclusion: &str) -> Job {
    Job {
        name: name.into(),
        conclusion: Some(conclusion.into()),
        partial_log: false,
        tests: vec![],
    }
}

/// The state of a tip with this push run and the merge-group run that tested the same commit.
fn state(jobs: Vec<Job>) -> State {
    let run = |id, event: &str, refname: &str, jobs| Run {
        id,
        event: event.into(),
        attempts: vec![Attempt {
            number: 1,
            status: "completed".into(),
            conclusion: Some("success".into()),
            started: 0,
            concluded: 1,
            tier: "hosted".into(),
            jobs,
        }],
        refname: refname.into(),
        fast: false,
    };
    let runs = [
        run(2, "push", "main", jobs),
        run(1, "merge_group", "gh-readonly-queue/main/pr-1", vec![]),
    ];
    evaluate(&matrix_from_toml(MATRIX).unwrap(), &runs, 0, 100, 1800)
}

/// Every skipped job, matrix templates included, is no missing check.
#[test]
fn a_push_that_skips_every_suite_after_its_merge_group_run_reads_green() {
    assert_eq!(state(skipped_push_jobs()), State::Green);
}

/// The publisher's failure leaves its run green, so it leaves the commit green too.
#[test]
fn a_failed_publisher_does_not_turn_the_commit_red() {
    let mut jobs = skipped_push_jobs();
    let publisher = jobs.iter_mut().find(|job| job.name == PUBLISHER).unwrap();
    publisher.conclusion = Some("failure".into());
    assert_eq!(state(jobs), State::Green);
}

/// The skips count only under a green gate, and a job that is not listed is still missing.
#[test]
fn skipped_suites_read_red_without_the_gate_or_when_a_job_is_not_listed() {
    let mut failed = skipped_push_jobs();
    failed.last_mut().unwrap().conclusion = Some("failure".into());
    assert!(matches!(state(failed), State::Red { .. }));
    for template in [
        "Python tests, general",
        "Python tests, Postgres",
        "Rust workspace tests",
        "Rust worker crate",
    ] {
        let mut jobs = skipped_push_jobs();
        let before = jobs.len();
        jobs.retain(|job| !(job.name.contains("${{") && job.name.contains(template)));
        assert_eq!(jobs.len() + 1, before, "{template}");
        assert!(matches!(state(jobs), State::Red { .. }), "{template}");
    }
}
