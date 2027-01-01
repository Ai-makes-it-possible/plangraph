//! Persist one install watch for the controller's exact merged run.
mod controller;
pub(in crate::keeper_policy::refresh_preview) use controller::{controller_state, tick};
#[cfg(test)]
mod tests;

use super::Coverage;
use crate::host_sync::release::receipt_health::{Run, UnitHealth};
use chrono::{DateTime, TimeDelta, Utc};
use pg_worker_core::run::{
    chain_record::{self, Activation, GoalAnswer, Install, LandingQueue, Receipt},
    chain_record_pick::content_digest,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

type Goals = BTreeMap<String, BTreeSet<String>>;

/// Host goals and their answers must belong to the same current activation as the merge.
fn answer(unit: &str, binaries: &BTreeSet<String>, health: Option<&UnitHealth>) -> GoalAnswer {
    if let Some(binary) = unit.strip_prefix("bin:") {
        return if binaries.contains(binary) {
            GoalAnswer::Passed
        } else {
            GoalAnswer::Unclear
        };
    }
    match health {
        Some(read) if read.watch_failed() => GoalAnswer::Failed,
        Some(read)
            if !read.failed()
                && read.current == Some(true)
                && read.run == Run::Proven
                && read.activation_proven =>
        {
            GoalAnswer::Passed
        }
        _ => GoalAnswer::Unclear,
    }
}

/// The core pipeline needs a full day of observation on each host that runs it.
fn watch_period(goals: &BTreeSet<String>) -> TimeDelta {
    let core = goals.iter().any(|goal| {
        matches!(
            goal.strip_suffix(".service")
                .or_else(|| goal.strip_suffix(".timer"))
                .unwrap_or(goal),
            "pg-spawnd-serve"
                | "pg-feeder"
                | "plangraph-review-probe"
                | "plangraph-land-queue"
                | "plangraph-host-sync"
                | "plangraph-keeper"
                | "pg-merge-close"
                | "pg-merge-close-continue"
                | "bin:plangraph"
                | "bin:pg-spawnd"
        )
    });
    TimeDelta::hours(if core { 24 } else { 2 })
}

/// Advance a host using only samples from the same activation and a ten-minute
/// timer with up to one missed scheduled sample.
fn sample(
    computer: &str,
    units: &BTreeSet<String>,
    release: Option<&super::HostRelease>,
    last: Option<&Activation>,
    digest: &str,
    now: DateTime<Utc>,
) -> Activation {
    let revision = release.map_or("", |row| row.0.as_str());
    let activation = release.and_then(|row| row.4.as_deref()).unwrap_or_default();
    let mut processes = BTreeMap::new();
    let mut answers = BTreeMap::new();
    for unit in units {
        let value = if let Some(row) = release.filter(|_| !activation.is_empty()) {
            let health = serde_json::from_value::<UnitHealth>(row.3[unit].clone()).ok();
            if let Some(process) = health.as_ref().and_then(|read| read.process.as_deref()) {
                processes.insert(unit, process.to_owned());
            }
            answer(unit, &row.2, health.as_ref())
        } else {
            GoalAnswer::Unclear
        };
        answers.insert(unit.clone(), value);
    }
    let continuity = (!processes.is_empty()).then(|| content_digest(json!(processes)));
    let start = last
        .filter(|row| {
            row.activation == activation && row.continuity == continuity && row.answers == answers
        })
        .map_or(now, |row| row.watch_start);
    let passed =
        !activation.is_empty() && answers.values().all(|answer| *answer == GoalAnswer::Passed);
    let end = if passed && now - start >= watch_period(units) {
        last.filter(|row| row.watch_start == start && row.watch_end > start)
            .map_or(now, |row| row.watch_end)
    } else {
        start
    };
    Activation {
        computer: computer.into(),
        contains_merge_commit: release.is_some(),
        activation: activation.into(),
        revision: revision.into(),
        acceptance_digest: digest.into(),
        answers,
        continuity,
        watch_start: start,
        watch_end: end,
    }
}

/// Reduce one aggregate snapshot, including withdrawing proof when its input disappears.
fn observe(
    state: &Path,
    run: &str,
    queued: Option<&Receipt<LandingQueue>>,
    scope: super::Result<Goals>,
    releases: &Coverage,
    now: DateTime<Utc>,
) -> super::Result<Option<Receipt<Install>>> {
    let prior = chain_record::read::<Install>(state, run).map_err(|e| e.to_string())?;
    let Some(mut common) = queued
        .map(|row| &row.common)
        .or_else(|| prior.as_ref().map(|row| &row.common))
        .cloned()
    else {
        return Ok(None);
    };
    let mut detail = Install::default();
    let prior_digest = prior.as_ref().and_then(landing_digest);
    let (status, reason) = match scope {
        Err(reason) => {
            detail.acceptance_digest = prior_digest.map(str::to_owned);
            detail.failures = observed_failures(prior.as_ref());
            ("pending", Some(reason))
        }
        Ok(goals) => {
            let landing = &queued
                .filter(|row| row.common.state == "merged")
                .ok_or("merged receipt missing")?
                .detail
                .landing;
            let merge = landing
                .merge_commit
                .as_deref()
                .ok_or("selected merge missing")?;
            let digest = content_digest(json!([
                common.writer_run_id,
                common.batch_id,
                common.repository,
                common.items,
                landing,
                goals
            ]));
            let previous = prior.as_ref().filter(|_| prior_digest == Some(&digest));
            detail.failures = observed_failures(previous);
            let continuous = previous.filter(|row| {
                now >= row.common.time && now - row.common.time <= TimeDelta::minutes(20)
            });
            for (host, units) in &goals {
                let release = releases.get(host).and_then(Option::as_ref).filter(|row| {
                    row.1.contains(merge) && landing.merge_time.is_some_and(|at| at <= now)
                });
                let last = continuous.and_then(|row| {
                    row.detail
                        .entries
                        .iter()
                        .find(|entry| &entry.computer == host)
                });
                let entry = sample(host, units, release, last, &digest, now);
                detail.failures.extend(failed_goals(&entry));
                detail.entries.push(entry);
            }
            detail.acceptance_digest = Some(digest);
            if !detail.failures.is_empty() {
                (
                    "failed",
                    Some(
                        detail
                            .failures
                            .iter()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", "),
                    ),
                )
            } else if goals.is_empty() {
                ("no_install", Some("verified empty deployment scope".into()))
            } else if detail
                .entries
                .iter()
                .all(|entry| entry.watch_end > entry.watch_start)
            {
                ("installed", None)
            } else {
                (
                    "pending",
                    Some("required coverage or watch time outstanding".into()),
                )
            }
        }
    };
    common.state = status.into();
    common.reason = reason;
    common.time = now;
    common.attempt = prior
        .as_ref()
        .map_or(1, |row| row.common.attempt.saturating_add(1));
    let live_sample = detail.entries.iter().any(|entry| {
        !entry.answers.is_empty()
            && entry
                .answers
                .values()
                .all(|answer| *answer == GoalAnswer::Passed)
    });
    let saved = prior
        .filter(|row| {
            row.detail == detail
                && row.common.state == common.state
                && row.common.reason == common.reason
                && (!live_sample || row.common.time == now)
        })
        .unwrap_or(Receipt { common, detail });
    chain_record::write_install_checked(state, &saved, queued).map_err(|e| e.to_string())?;
    Ok(Some(saved))
}

/// Recover the binding on receipts written before empty scopes carried it explicitly.
fn landing_digest(row: &Receipt<Install>) -> Option<&str> {
    row.detail.acceptance_digest.as_deref().or_else(|| {
        let first = &row.detail.entries.first()?.acceptance_digest;
        row.detail
            .entries
            .iter()
            .all(|entry| entry.acceptance_digest == *first)
            .then_some(first.as_str())
    })
}

/// Carry failure facts across missing authority and migrate the old single reason.
fn observed_failures(prior: Option<&Receipt<Install>>) -> BTreeSet<String> {
    let Some(row) = prior else {
        return BTreeSet::new();
    };
    let mut failures = row.detail.failures.clone();
    if failures.is_empty() && row.common.state == "failed" {
        failures.extend(row.common.reason.clone());
        failures.extend(row.detail.entries.iter().flat_map(failed_goals));
    }
    failures
}

/// Identify every failed host and goal, including the installation that failed.
fn failed_goals(entry: &Activation) -> impl Iterator<Item = String> + '_ {
    entry
        .answers
        .iter()
        .filter(|(_, answer)| **answer == GoalAnswer::Failed)
        .map(|(goal, _)| {
            format!(
                "{}: {goal} failed on activation {}",
                entry.computer, entry.activation
            )
        })
}
