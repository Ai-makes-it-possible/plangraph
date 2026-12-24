use super::*;
use crate::runner::queue::hand_out::{assign, attempt, line, JOBS};

const RUN: u64 = 500;
const QUEUED: &str = "actions/runs?status=queued&per_page=100";
const RUNNING: &str = "actions/runs?status=in_progress&per_page=100";

/// The path of one run's latest jobs.
fn jobs_of(run: u64) -> String {
    format!("actions/runs/{run}/jobs?filter=latest&per_page=100")
}

/// Two enrolled runners, both online.
fn two() -> Pool {
    let mut two = pool(true);
    two.runners.push(Admitted {
        id: 8,
        online: true,
        canary_job_id: 124,
    });
    two
}

/// A job as the run jobs API lists it.
fn job(status: &str, label: &str, runner: Option<u64>) -> Value {
    json!({"status": status, "labels": [label], "runner_id": runner})
}

/// A repository with these jobs in one other in-progress run; this run is listed as well.
fn repository(other: &[Value]) -> Fake {
    let mut api = Fake::default();
    api.list(QUEUED, "workflow_runs", vec![]);
    let running = vec![json!({"id": RUN}), json!({"id": 9})];
    api.list(RUNNING, "workflow_runs", running);
    api.list(&jobs_of(9), "jobs", other.to_vec());
    api
}

#[test]
fn queue_hand_out_gives_one_job_to_each_free_runner() {
    let mut api = repository(&[]);
    assert_eq!(assign(&mut api, &pool(true), RUN).unwrap(), ["rust"]);
    assert_eq!(
        assign(&mut api, &two(), RUN).unwrap(),
        ["rust", "rust-test-1"]
    );
    let mut one_offline = two();
    one_offline.runners[1].online = false;
    assert_eq!(assign(&mut api, &one_offline, RUN).unwrap(), ["rust"]);
    assert_eq!(
        JOBS,
        [
            "rust",
            "rust-test-1",
            "rust-test-2",
            "rust-test-3",
            "rust-spike"
        ]
    );
}

#[test]
fn queue_hand_out_subtracts_the_pool_jobs_of_other_runs() {
    for busy in [
        job("queued", POOL, None),
        job("queued", POOL, Some(0)),
        job("in_progress", POOL, Some(7)),
        job("waiting", &POOL.to_uppercase(), None),
        job("in_progress", LABEL, Some(7)),
    ] {
        let mut api = repository(std::slice::from_ref(&busy));
        assert_eq!(assign(&mut api, &two(), RUN).unwrap(), ["rust"], "{busy}");
        assert_eq!(
            assign(&mut api, &pool(true), RUN),
            Err("no_free_runner"),
            "{busy}"
        );
    }
    // Finished jobs, hosted jobs and this run's own jobs occupy nothing.
    let mut api = repository(&[
        job("completed", POOL, Some(7)),
        job("in_progress", "ubuntu-24.04", Some(1000)),
    ]);
    api.list(&jobs_of(RUN), "jobs", vec![job("queued", POOL, None)]);
    assert_eq!(assign(&mut api, &two(), RUN).unwrap().len(), 2);
    // A run that moves between the two listings counts once.
    let mut api = repository(&[job("queued", POOL, None)]);
    api.list(QUEUED, "workflow_runs", vec![json!({"id": 9})]);
    assert_eq!(assign(&mut api, &two(), RUN).unwrap(), ["rust"]);
}

#[test]
fn queue_hand_out_counts_an_assigned_job_against_its_own_runner() {
    let mut offline_busy = two();
    offline_busy.runners[0].online = false;
    // The offline runner still lists its job; the online one is idle.
    let mut api = repository(&[job("in_progress", POOL, Some(7))]);
    assert_eq!(assign(&mut api, &offline_busy, RUN).unwrap(), ["rust"]);
    // Two jobs on one runner leave the other free; a job on a runner outside the pool takes nothing.
    let held = job("in_progress", POOL, Some(7));
    let mut api = repository(&[held.clone(), held, job("in_progress", POOL, Some(99))]);
    assert_eq!(assign(&mut api, &two(), RUN).unwrap(), ["rust"]);
}

#[test]
fn queue_hand_out_gives_nothing_on_any_doubt() {
    for missing in [QUEUED.to_owned(), RUNNING.to_owned(), jobs_of(9)] {
        let mut api = repository(&[]);
        api.lists.retain(|(path, _), _| *path != missing);
        assert!(assign(&mut api, &two(), RUN).is_err(), "{missing}");
    }
    for unknown in [
        json!({"status": "paused", "labels": [POOL]}),
        json!({"labels": [POOL]}),
        json!({"status": "queued"}),
        json!({"status": "queued", "labels": [5]}),
        json!({"status": "queued", "labels": [], "runner_id": "7"}),
    ] {
        let mut api = repository(std::slice::from_ref(&unknown));
        assert!(assign(&mut api, &two(), RUN).is_err(), "{unknown}");
    }
    let mut api = repository(&[]);
    api.list(QUEUED, "workflow_runs", vec![json!({"name": "x"})]);
    assert!(assign(&mut api, &two(), RUN).is_err());
}

#[test]
fn queue_hand_out_serves_only_the_first_attempt() {
    assert_eq!(attempt("1", "500"), Ok(500));
    for (number, run) in [("2", "500"), ("", "500"), ("1", ""), ("1", "0"), ("1", "x")] {
        assert!(attempt(number, run).is_err(), "{number} {run}");
    }
}

#[test]
fn queue_hand_out_prints_one_line_of_plain_words() {
    let jobs = ["rust".to_owned(), "rust-test-1".to_owned()];
    assert_eq!(line(POOL, &jobs), format!("{POOL} rust rust-test-1"));
    assert_eq!(line(HOSTED, &[]), "ubuntu-24.04");
}
