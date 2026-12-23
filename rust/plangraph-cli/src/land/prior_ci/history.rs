//! Find every failed Tests job of a branch. No later run, attempt or step clears one.

use super::{attempt_jobs, forge, Open, Red};
use crate::ci_watch::github::Github;

/// Every failed job of every attempt of this repository's branch. Attempts that failed before any
/// job did count only when no job is red.
pub(super) fn unresolved(gh: &mut impl Github, slug: &str, branch: &str) -> Result<Open, String> {
    let mut open = Open::new();
    let mut jobless = None;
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
        let failed_head = run["head_sha"]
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
                    || prior["head_sha"] != failed_head
                    || prior["head_branch"] != branch
                {
                    return Err(format!("prior CI: mismatched run {id} attempt {number}"));
                }
                &prior
            };
            match row["conclusion"].as_str() {
                Some("failure" | "timed_out" | "startup_failure" | "action_required") => {}
                Some("success" | "cancelled" | "skipped" | "neutral" | "stale") => continue,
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
            let found = Red {
                failed_head: failed_head.into(),
                run: id,
                attempt: number,
                jobs: red.iter().map(|job| job["id"].as_u64().unwrap()).collect(),
            };
            if red.is_empty() {
                jobless.get_or_insert((found, red));
            } else {
                open.push((found, red));
            }
        }
    }
    if open.is_empty() {
        open.extend(jobless);
    }
    Ok(open)
}
