//! A CI job that no runner takes, seen by two runs in a row.
use super::{Context, Observation, Severity, Signal};
use crate::runner::waiting::{self, Read, Report};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

pub(super) const ID: &str = "ci.waiting";
/// The oversight runner gives a check 30 seconds; the reads end before that.
const BUDGET: Duration = Duration::from_secs(25);

/// Read GitHub for the owners of the site file and judge the cases against the last run.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let until = Some(Instant::now() + BUDGET);
    evaluate_with(ctx, &waiting::Gh { until })
}

/// The check over one source of GitHub answers.
pub(super) fn evaluate_with(ctx: &Context<'_>, read: &dyn Read) -> Result<Observation, String> {
    let owners = waiting::owners(ctx.home)?;
    Ok(observe(
        &ctx.prior,
        &waiting::collect(read, &owners, ctx.now),
    ))
}

/// Whether an unread entry can hide the case: its own repository, or a read of all of them.
fn hidden(case: &str, unread: &[String]) -> bool {
    unread.iter().any(|entry| {
        entry.split_once(": ").is_none_or(|(repo, _)| {
            !repo.contains('/') || repo.contains(' ') || case.starts_with(&format!("{repo} "))
        })
    })
}

/// Signal each case that the last run saw too; remember the cases of this one.
fn observe(prior: &Value, report: &Report) -> Observation {
    let before: BTreeSet<&str> = prior["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    // A case of a repository that could not be read stays seen.
    let mut seen: BTreeSet<String> = before
        .iter()
        .filter(|case| hidden(case, &report.unread))
        .map(|case| (*case).to_owned())
        .collect();
    let mut signals = Vec::new();
    for case in &report.cases {
        let id = case.id();
        if before.contains(id.as_str()) {
            let summary = format!("no runner takes a CI job: {}", case.line());
            let mut signal = Signal::new(&id, Severity::Warn, &summary);
            signal.evidence = json!({"repository": case.repo, "workflow": case.workflow,
                "labels": case.labels, "age_seconds": case.age});
            signals.push(signal);
        }
        seen.insert(id);
    }
    Observation {
        signals,
        data: json!({"cases": seen, "unknown": report.unknown.len()}),
        complete: report.unread.is_empty(),
        blind: (!report.unread.is_empty())
            .then(|| format!("cannot read {}", report.unread.join("; "))),
    }
}
