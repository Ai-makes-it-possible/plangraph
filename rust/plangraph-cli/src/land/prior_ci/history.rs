//! Find the failed Tests jobs that no later attempt on the branch has proved fixed.

use super::{attempt_jobs, forge, Open, Red};
use crate::ci_watch::github::Github;
use chrono::DateTime;
use serde_json::Value;
use std::collections::BTreeSet;

/// One passed or failed attempt, placed by the time it started.
struct Attempt {
    started: i64,
    success: bool,
    run: u64,
    number: u64,
    head: String,
    jobs: Option<Vec<Value>>,
}

/// Every passed or failed Tests attempt of this repository's branch, newest start first.
fn completed(gh: &mut impl Github, slug: &str, branch: &str) -> Result<Vec<Attempt>, String> {
    let mut attempts = Vec::new();
    for run in forge::tests_runs(gh, branch)? {
        if run["head_branch"] != branch
            || !run["head_repository"]["full_name"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(slug))
        {
            continue;
        }
        let identity = |key| {
            run[key]
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or("invalid Tests attempt identity")
        };
        let id = identity("id")?;
        let attempt = identity("run_attempt")?;
        let head = run["head_sha"]
            .as_str()
            .filter(|sha| crate::land::chain::full_sha(sha))
            .ok_or("invalid Tests head identity")?;
        let mut jobs = None;
        if crate::wait_ci::verified_non_test_run(
            id,
            Some(attempt),
            &run["event"],
            &run["display_title"],
            |_| {
                let rows = attempt_jobs(gh, id, attempt)?;
                let result = serde_json::json!({"total_count": rows.len(), "jobs": rows});
                jobs = Some(rows);
                Ok(result)
            },
        )? {
            continue;
        }
        for number in (1..=attempt).rev() {
            let prior;
            let row = if number == attempt {
                &run
            } else {
                prior = gh.value(&format!("actions/runs/{id}/attempts/{number}"))?;
                if prior["id"] != id
                    || prior["run_attempt"] != number
                    || prior["head_sha"] != head
                    || prior["head_branch"] != branch
                {
                    return Err(format!("prior CI: mismatched run {id} attempt {number}"));
                }
                &prior
            };
            let success = match row["conclusion"].as_str() {
                Some("success") => true,
                Some("failure" | "timed_out" | "startup_failure" | "action_required") => false,
                Some("cancelled" | "skipped" | "neutral" | "stale") => continue,
                None if number == attempt
                    && matches!(
                        row["status"].as_str(),
                        Some("queued" | "in_progress" | "requested" | "waiting" | "pending")
                    ) =>
                {
                    continue
                }
                _ => {
                    return Err(format!(
                        "prior CI: unexpected conclusion for run {id} attempt {number}"
                    ))
                }
            };
            let started = row["run_started_at"]
                .as_str()
                .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
                .ok_or_else(|| format!("prior CI: run {id} attempt {number} has no start time"))?
                .timestamp_millis();
            attempts.push(Attempt {
                started,
                success,
                run: id,
                number,
                head: head.into(),
                jobs: jobs.take().filter(|_| number == attempt),
            });
        }
    }
    // A failure that started in the same instant as a success counts as the later one.
    attempts.sort_by_key(|row| std::cmp::Reverse((row.started, !row.success, row.run, row.number)));
    Ok(attempts)
}

/// Affected mode narrows what these jobs run.
fn selective(job: &str) -> bool {
    job.starts_with("Rust ") || job.starts_with("Python tests")
}

fn steps(job: &Value) -> impl Iterator<Item = &Value> {
    job["steps"].as_array().into_iter().flatten()
}

/// Only a full selection skips the affected step of the Linux workspace job. Workflows without that
/// step ran the workspace shards in affected runs too, so their jobs prove no full selection.
fn complete(jobs: &[Value]) -> bool {
    jobs.iter().any(|job| {
        job["name"] == "Rust workspace on Linux: fmt, clippy, tests"
            && job["conclusion"] == "success"
            && steps(job).any(|step| {
                step["name"] == "Affected Rust tests" && step["conclusion"] == "skipped"
            })
    })
}

/// What later successful attempts proved: jobs, unscoped for any run or else for their own run,
/// and the steps of each job that they executed.
#[derive(Default)]
struct Proved {
    jobs: BTreeSet<(Option<u64>, String)>,
    steps: BTreeSet<(String, String)>,
}

impl Proved {
    fn note(&mut self, run: u64, jobs: &[Value]) {
        let full = complete(jobs);
        for job in jobs.iter().filter(|job| job["conclusion"] == "success") {
            let Some(name) = job["name"].as_str() else {
                continue;
            };
            self.jobs
                .insert(((!full && selective(name)).then_some(run), name.into()));
            self.steps.extend(
                steps(job)
                    .filter(|step| step["conclusion"] == "success")
                    .filter_map(|step| Some((name.into(), step["name"].as_str()?.into()))),
            );
        }
    }

    /// The job passed where that counts, and each of its steps that did not pass has run and passed.
    fn covers(&self, run: u64, job: &Value) -> bool {
        let Some(name) = job["name"].as_str() else {
            return false;
        };
        (self.jobs.contains(&(None, name.into())) || self.jobs.contains(&(Some(run), name.into())))
            && steps(job)
                .filter(|step| {
                    !matches!(
                        step["conclusion"].as_str(),
                        Some("success" | "skipped" | "neutral")
                    )
                })
                .all(|step| {
                    step["name"]
                        .as_str()
                        .is_some_and(|step| self.steps.contains(&(name.into(), step.into())))
                })
    }
}

/// Every failed job that no later successful attempt proved fixed, newest first. An attempt that
/// failed before any job did counts only when no job is red and no later attempt succeeded.
pub(super) fn unresolved(gh: &mut impl Github, slug: &str, branch: &str) -> Result<Open, String> {
    let mut open = Open::new();
    let mut jobless = None;
    // Jobs of newer successful attempts are read only once an older red needs them.
    let mut unread = Vec::new();
    let mut proved = Proved::default();
    let mut succeeded = false;
    for attempt in completed(gh, slug, branch)? {
        if attempt.success {
            succeeded = true;
            unread.push(attempt);
            continue;
        }
        let jobs = match attempt.jobs {
            Some(rows) => rows,
            None => attempt_jobs(gh, attempt.run, attempt.number)?,
        };
        let mut red: Vec<_> = jobs
            .into_iter()
            .filter(|job| {
                !matches!(
                    job["conclusion"].as_str(),
                    Some("success" | "skipped" | "neutral")
                )
            })
            .collect();
        red.sort_by_key(|job| job["id"].as_u64());
        let failed_before_jobs = red.is_empty();
        if !failed_before_jobs {
            for newer in unread.drain(..) {
                let rows = match newer.jobs {
                    Some(rows) => rows,
                    None => attempt_jobs(gh, newer.run, newer.number)?,
                };
                proved.note(newer.run, &rows);
            }
            red.retain(|job| !proved.covers(attempt.run, job));
        }
        let found = Red {
            failed_head: attempt.head,
            run: attempt.run,
            attempt: attempt.number,
            jobs: red.iter().map(|job| job["id"].as_u64().unwrap()).collect(),
        };
        if !red.is_empty() {
            open.push((found, red));
        } else if failed_before_jobs && !succeeded {
            jobless.get_or_insert((found, red));
        }
    }
    if open.is_empty() {
        open.extend(jobless);
    }
    Ok(open)
}
