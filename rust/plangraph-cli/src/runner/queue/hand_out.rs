//! Hand at most one job of this run to each admitted runner that no other run is using. The hand-out is a
//! reading of the moment, not a reservation: a job that loses a race waits for the runner.
use super::{report, selection, var, Github, Pool, Value, HOSTED};
use std::collections::BTreeSet;
use std::path::Path;

/// The pool jobs of a merge-group run in hand-out order, each with the suites that start it, as the workflow
/// step names them: the replay tests. A job without a free runner goes to GitHub. The two builds that other
/// jobs wait for, `postgres-fixtures-build` and `helper`, are not listed: a pool run starts them with an
/// empty target, cargo home and compiler cache, and four of them broke their 30 minute limit on 2026-12-31
/// (each cost a merge run); on GitHub the same build takes 17 to 23 minutes. `rust` is not listed either:
/// its merge-run job took 29 to 30 minutes on the loaded pool and 13.6 to 18.7 on GitHub, where a job waited
/// 3 seconds to 7 minutes for a runner (median 98 seconds over 229 jobs). They return here when a warm pool
/// run is proven faster. No test shard is listed: its tests read /proc
/// of other processes and start user scopes, and a pool runner mounts /proc with hidepid=invisible and its
/// service has no user systemd bus.
pub(super) const JOBS: [(&str, &[&str]); 1] = [("rust-spike", &["CI_QUEUE_RUST_SPIKE"])];

/// Only the first attempt is served: a repeat of failed jobs reuses the outputs of the attempt before.
pub(super) fn attempt(number: &str, run: &str) -> Result<u64, &'static str> {
    if number != "1" {
        return Err("repeated_run");
    }
    let run = run.parse().ok().filter(|id| *id > 0);
    run.ok_or("invalid_run_id")
}

/// The leading jobs this run starts that fit the runners no other run occupies.
pub(super) fn assign(
    api: &mut impl Github,
    pool: &Pool,
    run: u64,
    selected: impl Fn(&str) -> bool,
) -> Result<Vec<String>, &'static str> {
    let free = free(api, pool, run)?;
    if free == 0 {
        return Err("no_free_runner");
    }
    let started = JOBS
        .iter()
        .filter(|(_, suites)| suites.iter().any(|suite| selected(suite)));
    let jobs: Vec<String> = started.take(free).map(|(job, _)| job.to_string()).collect();
    if jobs.is_empty() {
        return Err("no_pool_job_selected");
    }
    Ok(jobs)
}

/// The online admitted runners that hold no job of another run, less the jobs that still wait for the pool.
fn free(api: &mut impl Github, pool: &Pool, run: u64) -> Result<usize, &'static str> {
    let mut others = BTreeSet::new();
    // Queued first: a run that starts between the two reads appears in the second.
    for status in ["queued", "in_progress"] {
        let path = format!("actions/runs?status={status}&per_page=100");
        let listed = api.inventory(&path, "workflow_runs");
        for other in listed.map_err(|_| "run_list_unavailable")? {
            let id = other["id"].as_u64().filter(|id| *id > 0);
            others.insert(id.ok_or("unknown_run")?);
        }
    }
    others.remove(&run);
    let online = pool.runners.iter().filter(|r| r.online);
    let mut idle: BTreeSet<u64> = online.map(|r| r.id).collect();
    let mut waiting = 0;
    for id in others {
        let path = format!("actions/runs/{id}/jobs?filter=latest&per_page=100");
        let listed = api.inventory(&path, "jobs");
        for job in listed.map_err(|_| "job_list_unavailable")? {
            match claim(&job, pool)? {
                Some(Claim::Runner(runner)) => {
                    idle.remove(&runner);
                }
                Some(Claim::Waiting) => waiting += 1,
                None => {}
            }
        }
    }
    Ok(idle.len().saturating_sub(waiting))
}

/// What one unfinished job takes from the runners.
enum Claim {
    /// The runner it is assigned to.
    Runner(u64),
    /// A place on whichever pool runner frees up.
    Waiting,
}

/// What one job takes; a shape this code does not know is a doubt.
fn claim(job: &Value, pool: &Pool) -> Result<Option<Claim>, &'static str> {
    match job["status"].as_str() {
        Some("completed") => return Ok(None),
        Some("queued" | "in_progress" | "waiting" | "requested" | "pending") => {}
        _ => return Err("unknown_job"),
    }
    let mut pooled = false;
    for label in job["labels"].as_array().ok_or("unknown_job")? {
        let label = label.as_str().ok_or("unknown_job")?;
        pooled |= label.eq_ignore_ascii_case(&pool.label);
    }
    let runner = match &job["runner_id"] {
        Value::Null => 0,
        id => id.as_u64().ok_or("unknown_job")?,
    };
    if runner > 0 {
        return Ok(Some(Claim::Runner(runner)));
    }
    Ok(pooled.then_some(Claim::Waiting))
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
        let jobs = assign(&mut api, &pool, run, |suite| var(suite) == "true")?;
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
