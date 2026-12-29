//! Persist one install watch for the controller's exact merged run.
mod controller;
pub(in crate::keeper_policy::refresh_preview) use controller::tick;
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
fn answer(unit: &str, binaries: &BTreeSet<String>, health: &serde_json::Value) -> GoalAnswer {
    if let Some(binary) = unit.strip_prefix("bin:") {
        return if binaries.contains(binary) {
            GoalAnswer::Passed
        } else {
            GoalAnswer::Unclear
        };
    }
    match serde_json::from_value::<UnitHealth>(health[unit].clone()).ok() {
        Some(read) if read.failed() => GoalAnswer::Failed,
        Some(read) if read.current == Some(true) && read.run == Run::Proven => GoalAnswer::Passed,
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

/// Advance a host only while the same activation answers every goal.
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
    let answers = units
        .iter()
        .map(|unit| {
            let value = release
                .filter(|_| !activation.is_empty())
                .map_or(GoalAnswer::Unclear, |row| answer(unit, &row.2, &row.3));
            (unit.clone(), value)
        })
        .collect::<BTreeMap<_, _>>();
    let last = last.filter(|row| {
        row.activation == activation
            && row.revision == revision
            && row.answers == answers
            && row.watch_start <= now
            && row.watch_end <= now
    });
    let start = last.map_or(now, |row| row.watch_start);
    let passing =
        !activation.is_empty() && answers.values().all(|value| *value == GoalAnswer::Passed);
    let end = if passing && now - start >= watch_period(units) {
        last.filter(|row| row.watch_end > start)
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
        watch_start: start,
        watch_end: end,
    }
}

/// Publish changed evidence through the existing receipt writer and retry its pending notification.
fn observe(
    state: &Path,
    queued: &Receipt<LandingQueue>,
    goals: &Goals,
    releases: &Coverage,
    now: DateTime<Utc>,
) -> super::Result<Receipt<Install>> {
    use chain_record::Step;
    let run = &queued.common.writer_run_id;
    let landing = &queued.detail.landing;
    let merge = landing
        .merge_commit
        .as_deref()
        .ok_or("missing selected merge")?;
    let prior = chain_record::read::<Install>(state, run).map_err(|e| e.to_string())?;
    if prior.is_some() && !chain_record::owned(state, run, false).contains_key(Install::FILE) {
        return Err("install receipt belongs to another publisher".into());
    }
    let common = &queued.common;
    let digest = content_digest(json!([
        common.writer_run_id,
        common.batch_id,
        common.repository,
        common.items,
        [
            landing.number,
            landing.reviewed_head,
            landing.merge_run_id,
            merge,
            landing.merge_time
        ],
        goals
    ]));
    let previous = prior.as_ref().filter(|row| {
        row.detail.entries.len() == goals.len()
            && row
                .detail
                .entries
                .iter()
                .zip(goals.keys())
                .all(|(entry, host)| entry.acceptance_digest == digest && &entry.computer == host)
    });
    if let Some(row) = previous.filter(|row| row.common.state == "failed") {
        chain_record::write(state, row).map_err(|e| e.to_string())?;
        return Ok(row.clone());
    }
    let entries: Vec<_> = goals
        .iter()
        .enumerate()
        .map(|(index, (host, units))| {
            let release = releases.get(host).and_then(Option::as_ref).filter(|row| {
                row.1.contains(merge) && landing.merge_time.is_some_and(|at| at <= now)
            });
            sample(
                host,
                units,
                release,
                previous.map(|row| &row.detail.entries[index]),
                &digest,
                now,
            )
        })
        .collect();
    let mut common = queued.common.clone();
    (common.state, common.reason) = if entries
        .iter()
        .flat_map(|row| row.answers.values())
        .any(|answer| *answer == GoalAnswer::Failed)
    {
        ("failed".into(), Some("required host goal failed".into()))
    } else if !entries.is_empty()
        && entries
            .iter()
            .all(|entry| entry.watch_end > entry.watch_start)
    {
        ("installed".into(), None)
    } else {
        (
            "pending".into(),
            Some("required coverage or watch time outstanding".into()),
        )
    };
    common.time = now;
    common.attempt = prior
        .as_ref()
        .map_or(1, |row| row.common.attempt.saturating_add(1));
    let detail = Install { entries };
    let saved = previous
        .filter(|row| row.detail == detail && row.common.state == common.state)
        .cloned()
        .unwrap_or(Receipt { common, detail });
    chain_record::write(state, &saved).map_err(|e| e.to_string())?;
    Ok(saved)
}
