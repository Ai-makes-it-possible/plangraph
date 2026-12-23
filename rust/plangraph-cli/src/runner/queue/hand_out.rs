//! Hand at most one job of this run to each admitted runner that no other run is using. The hand-out is a
//! reading of the moment, not a reservation: a job that loses a race waits for the runner.
use super::{report, selection, var, Github, Pool, Value, HOSTED};
use std::collections::BTreeSet;
use std::path::Path;

/// The shards of the workflow's `rust-test` matrix.
const SHARDS: u8 = 3;

/// The pool jobs this run's suite selection starts, in hand-out order.
pub(super) fn wanted(rust: &str, affected: &str, spike: &str) -> Vec<String> {
    let mut jobs = Vec::new();
    if rust == "true" {
        jobs.push("rust".to_owned());
        if affected != "true" {
            jobs.extend((1..=SHARDS).map(|shard| format!("rust-test-{shard}")));
        }
    }
    if spike == "true" {
        jobs.push("rust-spike".to_owned());
    }
    jobs
}

/// Only the first attempt is served: a repeat of failed jobs reuses the outputs of the attempt before.
pub(super) fn attempt(number: &str, run: &str) -> Result<u64, &'static str> {
    if number != "1" {
        return Err("repeated_run");
    }
    let run = run.parse().ok().filter(|id| *id > 0);
    run.ok_or("invalid_run_id")
}

/// The leading jobs of `wanted` that fit the runners no other run occupies.
pub(super) fn assign(
    api: &mut impl Github,
    pool: &Pool,
    run: u64,
    mut wanted: Vec<String>,
) -> Result<Vec<String>, &'static str> {
    if wanted.is_empty() {
        return Err("no_selected_job");
    }
    let online = pool.runners.iter().filter(|r| r.online).count();
    let free = online.saturating_sub(busy(api, pool, run)?);
    if free == 0 {
        return Err("no_free_runner");
    }
    wanted.truncate(free);
    Ok(wanted)
}

/// Count the unfinished jobs of other runs that ask for the pool or sit on an admitted runner.
fn busy(api: &mut impl Github, pool: &Pool, run: u64) -> Result<usize, &'static str> {
    let mut others = BTreeSet::new();
    // Queued first: a run that starts between the two reads appears in the second.
    for status in ["queued", "in_progress"] {
        let path = format!("actions/runs?status={status}&per_page=100");
        let listed = api.pages(&path, Some("workflow_runs"));
        for other in listed.map_err(|_| "run_list_unavailable")? {
            let id = other["id"].as_u64().filter(|id| *id > 0);
            others.insert(id.ok_or("unknown_run")?);
        }
    }
    others.remove(&run);
    let mut busy = 0;
    for id in others {
        let path = format!("actions/runs/{id}/jobs?filter=latest&per_page=100");
        let listed = api.pages(&path, Some("jobs"));
        for job in listed.map_err(|_| "job_list_unavailable")? {
            busy += usize::from(occupies(&job, pool)?);
        }
    }
    Ok(busy)
}

/// Whether one job holds or waits for a pool runner; a shape this code does not know is a doubt.
fn occupies(job: &Value, pool: &Pool) -> Result<bool, &'static str> {
    match job["status"].as_str() {
        Some("completed") => return Ok(false),
        Some("queued" | "in_progress" | "waiting" | "requested" | "pending") => {}
        _ => return Err("unknown_job"),
    }
    let mut pooled = false;
    for label in job["labels"].as_array().ok_or("unknown_job")? {
        let label = label.as_str().ok_or("unknown_job")?;
        pooled |= label.eq_ignore_ascii_case(&pool.label);
    }
    let admitted = match &job["runner_id"] {
        Value::Null => false,
        id => {
            let id = id.as_u64().ok_or("unknown_job")?;
            pool.runners.iter().any(|r| r.id == id)
        }
    };
    Ok(pooled || admitted)
}

/// The one line the workflow step validates: the pool label and the jobs that may use it, or the hosted label.
pub(super) fn line(label: &str, jobs: &[String]) -> String {
    let words = std::iter::once(label).chain(jobs.iter().map(String::as_str));
    words.collect::<Vec<_>>().join(" ")
}

/// Decide for every pool job of a merge-group run at once; each doubt gives all of them to GitHub.
pub(in super::super) fn select_jobs(event_path: &Path) -> Result<i32, String> {
    let now = chrono::Utc::now().timestamp();
    let choice = attempt(&var("GITHUB_RUN_ATTEMPT"), &var("GITHUB_RUN_ID")).and_then(|run| {
        let (mut api, pool) = selection(event_path, now)?;
        let jobs = wanted(
            &var("CI_QUEUE_RUST"),
            &var("CI_QUEUE_AFFECTED"),
            &var("CI_QUEUE_RUST_SPIKE"),
        );
        let jobs = assign(&mut api, &pool, run, jobs)?;
        Ok((pool.label, jobs))
    });
    let (label, jobs, reason) = match choice {
        Ok((label, jobs)) => (label, jobs, "admitted_runner_free"),
        Err(reason) => (HOSTED.to_owned(), Vec::new(), reason),
    };
    report(now, serde_json::json!(jobs), &label, reason);
    println!("{}", line(&label, &jobs));
    Ok(0)
}
