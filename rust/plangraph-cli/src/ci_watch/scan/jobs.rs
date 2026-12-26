//! Classify failed jobs, retaining the pinned diagnosis for main baselines.
use super::*;

type Failures = (Vec<(String, String, String)>, BTreeSet<String>);

/// Read job failures and hand incomplete baseline reads back to the next scan.
pub(super) fn read_failures(
    gh: &mut impl Github,
    run: &Value,
    baseline: bool,
    owner_only: bool,
    dry: bool,
    corroborated: &BTreeMap<u64, BTreeSet<String>>,
    output: &mut Vec<String>,
) -> Result<Option<Failures>> {
    let run_id = number(run, "id")?;
    let jobs = if baseline {
        let attempt = number(run, "run_attempt")?;
        match logs::attempt_jobs(gh, run_id, attempt) {
            Ok(jobs) => jobs,
            Err(error) => {
                output.push(format!(
                    "baseline diagnosis pending: run {run_id}: {}",
                    logs::scrub(&error)
                ));
                return Ok(None);
            }
        }
    } else {
        gh.pages(
            &format!("actions/runs/{run_id}/jobs?filter=latest&per_page=100"),
            Some("jobs"),
        )
        .unwrap_or_default()
    };
    let mut failures = Vec::new();
    let mut rust_regressions = BTreeSet::new();
    let mut classified = false;
    let mut diagnosis_pending = false;
    for job in jobs {
        if !failed(&job) {
            continue;
        }
        let name = logs::scrub(text(&job, "name")?);
        let job_id = number(&job, "id")?;
        let log = match gh.log(job_id) {
            Ok(log) => log,
            Err(error) if baseline => {
                diagnosis_pending = true;
                output.push(format!(
                    "baseline diagnosis pending: run {run_id} job {job_id}: {}",
                    logs::scrub(&error)
                ));
                continue;
            }
            Err(_) => "Job log unavailable; inspect the failed job on GitHub".into(),
        };
        if owner_only && !dry {
            rust_regressions.extend(logs::nextest_failures(&log));
        }
        for (test, excerpt) in logs::failures(&log) {
            let test = logs::scrub(&test);
            // The lesson owns this failure, but a train still needs its red-run notification.
            if owner_only
                || !corroborated
                    .get(&job_id)
                    .is_some_and(|ids| ids.contains(&test))
            {
                failures.push((name.clone(), test, excerpt));
            } else {
                classified = true;
            }
        }
    }
    if diagnosis_pending {
        return Ok(None);
    }
    if failures.is_empty() && !classified {
        failures.push((
            fix_key::WORKFLOW_JOB.into(),
            fix_key::JOB_FAILURE.into(),
            "No failing job logs available".into(),
        ));
    }
    Ok(Some((failures, rust_regressions)))
}
