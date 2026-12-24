//! Which jobs of an attempt answer for an expected job, including jobs its selection skipped.
use super::main_state::{Attempt, Job, Matrix};

/// A green scheduled no-op has a successful select and ci-gate and every other job skipped.
pub(super) fn scheduled_noop(matrix: &Matrix, attempt: &Attempt) -> bool {
    let select = |job: &Job| matrix.suite(&attempt.tier, &job.name) == Some("select");
    let gate = |job: &Job| job.name == "ci-gate";
    attempt.status == "completed"
        && attempt.conclusion.as_deref() == Some("success")
        && attempt
            .jobs
            .iter()
            .any(|job| select(job) && job_ok(job, false))
        && attempt
            .jobs
            .iter()
            .any(|job| gate(job) && job_ok(job, false))
        && attempt
            .jobs
            .iter()
            .filter(|job| !select(job) && !gate(job))
            .all(|job| job.conclusion.as_deref() == Some("skipped"))
}

/// A job counts as satisfied when it succeeded, or was skipped by the suite selection of a push: the
/// attempt's select job and its ci-gate job both succeeded (ci-gate validates every selected suite).
pub(super) fn job_ok(job: &Job, skip_allowed: bool) -> bool {
    match job.conclusion.as_deref() {
        Some("success") => true,
        Some("skipped") => skip_allowed,
        _ => false,
    }
}

/// Skips are allowed for a suite other than select and ci-gate, which must themselves succeed.
pub(super) fn skip_allowed(matrix: &Matrix, attempt: &Attempt, suite: &str) -> bool {
    !matches!(suite, "select" | "ci-gate")
        && ["select", "ci-gate"].iter().all(|gate| {
            attempt.jobs.iter().any(|j| {
                matrix.suite(&attempt.tier, &j.name) == Some(*gate)
                    && j.conclusion.as_deref() == Some("success")
            })
        })
}

/// The attempt's jobs for one expected name; a skipped matrix job answers for every name it would expand to.
pub(super) fn answering<'a>(
    attempt: &'a Attempt,
    expected: &'a str,
    skips: bool,
) -> impl Iterator<Item = &'a Job> {
    attempt.jobs.iter().filter(move |job| {
        job.name == expected
            || (skips
                && job.conclusion.as_deref() == Some("skipped")
                && expands_to(&job.name, expected))
    })
}

/// GitHub lists a matrix job skipped before expansion once, under its `${{ }}` name template: the text
/// before it is kept, and what follows is a shard number or one of the expression's quoted choices.
fn expands_to(template: &str, expected: &str) -> bool {
    template
        .split_once("${{")
        .is_some_and(|(prefix, expression)| {
            expected.strip_prefix(prefix).is_some_and(|rest| {
                prefix.ends_with("(shard ") || expression.contains(&format!("'{rest}'"))
            })
        })
}

#[cfg(test)]
#[path = "main_skipped_tests.rs"]
mod tests;
