use super::*;
use crate::runner::queue::hand_out::{assign, attempt, line, wanted};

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
    api.lists.insert(QUEUED.into(), vec![]);
    api.lists
        .insert(RUNNING.into(), vec![json!({"id": RUN}), json!({"id": 9})]);
    api.lists.insert(jobs_of(9), other.to_vec());
    api
}

/// Everything a full run can start.
fn all() -> Vec<String> {
    wanted("true", "false", "true")
}

#[test]
fn queue_jobs_follow_the_suite_selection_in_order() {
    assert_eq!(
        all(),
        [
            "rust",
            "rust-test-1",
            "rust-test-2",
            "rust-test-3",
            "rust-spike"
        ]
    );
    assert_eq!(wanted("true", "true", "true"), ["rust", "rust-spike"]);
    assert_eq!(wanted("false", "false", "true"), ["rust-spike"]);
    assert!(wanted("", "", "").is_empty());
}

#[test]
fn queue_hand_out_gives_one_job_to_each_free_runner() {
    let mut api = repository(&[]);
    assert_eq!(assign(&mut api, &pool(true), RUN, all()).unwrap(), ["rust"]);
    assert_eq!(
        assign(&mut api, &two(), RUN, all()).unwrap(),
        ["rust", "rust-test-1"]
    );
    let mut one_offline = two();
    one_offline.runners[1].online = false;
    assert_eq!(
        assign(&mut api, &one_offline, RUN, all()).unwrap(),
        ["rust"]
    );
    assert_eq!(
        assign(&mut api, &two(), RUN, wanted("true", "true", "true")).unwrap(),
        ["rust", "rust-spike"]
    );
}

#[test]
fn queue_hand_out_subtracts_the_pool_jobs_of_other_runs() {
    for busy in [
        job("queued", POOL, None),
        job("in_progress", POOL, Some(7)),
        job("waiting", &POOL.to_uppercase(), None),
        job("in_progress", LABEL, Some(7)),
    ] {
        let mut api = repository(std::slice::from_ref(&busy));
        assert_eq!(
            assign(&mut api, &two(), RUN, all()).unwrap(),
            ["rust"],
            "{busy}"
        );
        assert_eq!(
            assign(&mut api, &pool(true), RUN, all()),
            Err("no_free_runner"),
            "{busy}"
        );
    }
    // Finished jobs, hosted jobs and this run's own jobs occupy nothing.
    let mut api = repository(&[
        job("completed", POOL, Some(7)),
        job("in_progress", "ubuntu-24.04", Some(1000)),
    ]);
    api.lists
        .insert(jobs_of(RUN), vec![job("queued", POOL, None)]);
    assert_eq!(assign(&mut api, &two(), RUN, all()).unwrap().len(), 2);
    // A run that moves between the two listings counts once.
    let mut api = repository(&[job("queued", POOL, None)]);
    api.lists.insert(QUEUED.into(), vec![json!({"id": 9})]);
    assert_eq!(assign(&mut api, &two(), RUN, all()).unwrap(), ["rust"]);
}

#[test]
fn queue_hand_out_gives_nothing_on_any_doubt() {
    for missing in [QUEUED.to_owned(), RUNNING.to_owned(), jobs_of(9)] {
        let mut api = repository(&[]);
        api.lists.remove(&missing);
        assert!(assign(&mut api, &two(), RUN, all()).is_err(), "{missing}");
    }
    for unknown in [
        json!({"status": "paused", "labels": [POOL]}),
        json!({"labels": [POOL]}),
        json!({"status": "queued"}),
        json!({"status": "queued", "labels": [5]}),
        json!({"status": "queued", "labels": [], "runner_id": "7"}),
    ] {
        let mut api = repository(std::slice::from_ref(&unknown));
        assert!(assign(&mut api, &two(), RUN, all()).is_err(), "{unknown}");
    }
    let mut api = repository(&[]);
    api.lists.insert(QUEUED.into(), vec![json!({"name": "x"})]);
    assert!(assign(&mut api, &two(), RUN, all()).is_err());
    // Nothing to place needs no read.
    assert_eq!(
        assign(&mut Fake::default(), &two(), RUN, vec![]),
        Err("no_selected_job")
    );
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
    assert_eq!(line(POOL, &all()[..2]), format!("{POOL} rust rust-test-1"));
    assert_eq!(line(HOSTED, &[]), "ubuntu-24.04");
}
