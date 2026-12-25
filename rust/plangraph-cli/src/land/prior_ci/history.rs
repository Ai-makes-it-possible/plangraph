//! Find the failed Tests jobs of a branch that no verified full green run on it covers.

use super::{attempt_jobs, forge, Open, Red};
use crate::ci_watch::github::Github;
use crate::land::{ci_full, go_collect, go_verify, main_gh};
use chrono::DateTime;
use serde_json::Value;
use std::collections::BTreeSet;

/// One failed attempt with the time it started, when the forge reports it.
struct Failed {
    started: Option<i64>,
    red: Red,
    jobs: Vec<Value>,
}

/// One successful attempt, placed by the creation of its run: every job in it ran later.
struct Green {
    created: i64,
    run: u64,
    attempt: u64,
    head: String,
    dispatch: bool,
}

impl Green {
    fn follows(&self, failed: &Failed) -> bool {
        (failed.red.run == self.run && failed.red.attempt < self.attempt)
            || failed.started.is_some_and(|started| started < self.created)
    }
}

fn time(value: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|time| time.timestamp_millis())
}

/// A full run splits a suite over its own number of shards, so the suite is what it covers.
fn suite(job: &str) -> String {
    let name = main_gh::job_name(job);
    match name.split_once(" (shard ") {
        Some((suite, _)) => suite.into(),
        None => name,
    }
}

/// The newest of these attempts that ran every job of the full matrix green, with the suites it
/// ran. A pull request run also needs the publisher's `ci-full` witness of its head's tree.
fn baseline(
    gh: &mut impl Github,
    slug: &str,
    mut greens: Vec<Green>,
) -> Result<Option<(Green, BTreeSet<String>)>, String> {
    let matrix = main_gh::matrix_from_toml(main_gh::MATRIX)?;
    let publisher = main_gh::ci_publisher();
    greens.sort_by_key(|green| std::cmp::Reverse((green.created, green.run, green.attempt)));
    for green in greens {
        let attempt = u32::try_from(green.attempt).map_err(|_| "invalid Tests attempt identity")?;
        let target = go_collect::Target {
            repo: slug,
            pr: 0,
            run: green.run,
            attempt,
            publisher,
        };
        let (tier, jobs) = go_collect::collect_jobs(gh, target, &green.head)?;
        let mut refusals = Vec::new();
        go_verify::full_jobs(&matrix, &tier, &jobs, &mut refusals);
        if !refusals.is_empty() {
            continue;
        }
        if !green.dispatch {
            let tree = gh.value(&format!("git/commits/{}", green.head))?["tree"]["sha"]
                .as_str()
                .ok_or("prior CI: the forge reports no tree for a green run")?
                .to_owned();
            let statuses = gh.pages(
                &format!("commits/{}/statuses?per_page=100", green.head),
                None,
            )?;
            if !ci_full::attempts(&statuses, &tree, publisher)
                .get(&green.run)
                .and_then(|attempts| attempts.get(&attempt))
                .is_some_and(|(_, passed)| *passed)
            {
                continue;
            }
        }
        let suites = jobs
            .iter()
            .filter(|job| job.conclusion.as_deref() == Some("success"))
            .map(|job| suite(&job.name))
            .collect();
        return Ok(Some((green, suites)));
    }
    Ok(None)
}

/// Every failed job of this repository's branch that the newest full green run does not cover.
/// Attempts that failed before any job did count only when no job is red.
pub(super) fn unresolved(gh: &mut impl Github, slug: &str, branch: &str) -> Result<Open, String> {
    let mut failures = Vec::new();
    let mut greens = Vec::new();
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
            match row["conclusion"].as_str() {
                Some("failure" | "timed_out" | "startup_failure" | "action_required") => {}
                Some("success") => {
                    let dispatch = run["event"] == go_verify::DISPATCH_EVENT;
                    if let Some(created) = time(&run["created_at"])
                        .filter(|_| dispatch || run["event"] == go_verify::EVENT)
                    {
                        greens.push(Green {
                            created,
                            run: id,
                            attempt: number,
                            head: head.into(),
                            dispatch,
                        });
                    }
                    continue;
                }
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
            }
            let jobs = match jobs.take().filter(|_| number == attempt) {
                Some(rows) => rows,
                None => attempt_jobs(gh, id, number)?,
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
            failures.push(Failed {
                started: time(&row["run_started_at"]),
                red: Red {
                    failed_head: head.into(),
                    run: id,
                    attempt: number,
                    jobs: red.iter().map(|job| job["id"].as_u64().unwrap()).collect(),
                },
                jobs: red,
            });
        }
    }
    greens.retain(|green| failures.iter().any(|failed| green.follows(failed)));
    if let Some((green, suites)) = baseline(gh, slug, greens)? {
        failures.retain_mut(|failed| {
            if !green.follows(failed) {
                return true;
            }
            let jobless = failed.jobs.is_empty();
            failed.jobs.retain(|job| {
                !job["name"]
                    .as_str()
                    .is_some_and(|name| suites.contains(&suite(name)))
            });
            failed.red.jobs = failed
                .jobs
                .iter()
                .filter_map(|job| job["id"].as_u64())
                .collect();
            !jobless && !failed.jobs.is_empty()
        });
    }
    let (mut open, jobless): (Open, Open) = failures
        .into_iter()
        .map(|failed| (failed.red, failed.jobs))
        .partition(|(_, jobs)| !jobs.is_empty());
    if open.is_empty() {
        open.extend(jobless.into_iter().next());
    }
    Ok(open)
}
