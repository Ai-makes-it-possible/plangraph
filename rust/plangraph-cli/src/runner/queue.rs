//! The short-lived merge-queue placement record and the protected CLI entry points.
mod hand_out;
mod load;
mod origin;
mod refresh;
#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;

use crate::ci_watch::github::{Gh, Github};
pub(super) use hand_out::select_jobs;
use refresh::{refresh, CANARY_VERSION};
#[cfg(test)]
use refresh::{PoolWriter, CANARY_JOB, WORKFLOW};
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::path::Path;

pub(super) const ITEM: &str = "plangraph:CI-MERGE-GROUP-WITHIN-25-MIN";
const POOL_VARIABLE: &str = "CI_QUEUE_LINUX_POOL";
const HOSTED: &str = "ubuntu-24.04";
const TTL: i64 = 900;
/// Per-runner labels approved by policy, one runner for each; a computer with several runners has several labels.
const APPROVED_LABELS: [&str; 5] = [
    "plangraph-linux-dell",
    "plangraph-linux-ws",
    "plangraph-linux-ws-2",
    "plangraph-linux-ws-3",
    "plangraph-linux-tower",
];
/// The pool holds at most this many runners, whichever approved labels they carry.
const MAX_RUNNERS: usize = 3;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Admitted {
    id: u64,
    online: bool,
    canary_job_id: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pool {
    /// Version of the canary checks its runners have passed; a record without it, or of another version, places no job.
    canary_version: u32,
    repository_id: u64,
    label: String,
    observed_at: i64,
    expires_at: i64,
    runners: Vec<Admitted>,
}

struct CanaryLabels(BTreeMap<String, String>);

impl<'de> Deserialize<'de> for CanaryLabels {
    /// Deserialize each slot exactly once, including repeated JSON keys.
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Slots;
        impl<'de> Visitor<'de> for Slots {
            type Value = CanaryLabels;

            /// Describe the format expected from repository settings.
            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("unique canary slots with scalar string labels")
            }

            /// Reject duplicate slot names before the map can overwrite a label.
            fn visit_map<M: MapAccess<'de>>(self, mut entries: M) -> Result<Self::Value, M::Error> {
                let mut labels = BTreeMap::new();
                while let Some((key, label)) = entries.next_entry()? {
                    if labels.insert(key, label).is_some() {
                        return Err(de::Error::custom("duplicate canary slot"));
                    }
                }
                Ok(CanaryLabels(labels))
            }
        }
        input.deserialize_map(Slots)
    }
}

impl Pool {
    /// The scheduler accepts one short-lived scalar label and independently qualified online IDs.
    fn placement(&self, repository_id: u64, now: i64) -> Result<&str, &'static str> {
        if repository_id == 0 || self.repository_id != repository_id || !pool_label(&self.label) {
            return Err("wrong_repositories_or_pool_label");
        }
        if self.canary_version != CANARY_VERSION {
            return Err("other_canary_version");
        }
        if self.observed_at <= 0
            || now < self.observed_at
            || now >= self.expires_at
            || self.expires_at.checked_sub(self.observed_at) != Some(TTL)
        {
            return Err("stale_pool_record");
        }
        let mut ids = BTreeSet::new();
        let mut jobs = BTreeSet::new();
        if self.runners.len() > MAX_RUNNERS
            || !self.runners.iter().all(|r| {
                r.id > 0 && r.canary_job_id > 0 && ids.insert(r.id) && jobs.insert(r.canary_job_id)
            })
        {
            return Err("invalid_pool_inventory");
        }
        if !self.runners.iter().any(|r| r.online) {
            return Err("no_admitted_runner_online");
        }
        Ok(&self.label)
    }
}

/// Keep administrative REST paths and runner config URLs bound to one repository.
pub(super) fn repository_slug(raw: &str) -> bool {
    raw.split_once('/').is_some_and(|(owner, repo)| {
        [owner, repo].into_iter().all(|s| {
            !s.is_empty()
                && !s.bytes().all(|b| b == b'.')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    })
}

/// Only these policy-approved labels may be bound to enrollment slots.
pub(super) fn per_runner_label(label: &str) -> bool {
    APPROVED_LABELS.contains(&label)
}

/// Require an unambiguous scalar custom label from the dedicated pool namespace.
fn pool_label(label: &str) -> bool {
    label
        .strip_prefix("plangraph-queue-")
        .is_some_and(identifier)
}

/// Limit labels and slot keys to one literal safe argument.
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Decode explicit enrollment slots, rejecting arrays and multiple slots for the same label.
fn canary_labels(raw: &str) -> Result<BTreeMap<String, String>, String> {
    let CanaryLabels(labels) = serde_json::from_str(raw)
        .map_err(|_| "CI_QUEUE_CANARY_LABELS must map slots to scalar labels")?;
    let distinct: BTreeSet<_> = labels.values().collect();
    if labels.is_empty()
        || labels.len() > MAX_RUNNERS
        || distinct.len() != labels.len()
        || !labels
            .iter()
            .all(|(slot, label)| identifier(slot) && per_runner_label(label))
    {
        return Err(
            "CI_QUEUE_CANARY_LABELS must map distinct slots to approved per-runner labels".into(),
        );
    }
    Ok(labels)
}

/// Resolve a dispatch slot from settings; its value is safe as a single workflow output.
pub(super) fn canary(slot: &str) -> Result<i32, String> {
    let labels = canary_labels(&var("CI_QUEUE_CANARY_LABELS"))?;
    let label = labels.get(slot).ok_or("unknown runner canary slot")?;
    println!("{label}");
    Ok(0)
}

/// Publish a fresh authenticated pool view from the landing host.
pub(super) fn publish(home: &Path) -> Result<i32, String> {
    let (mut api, repo_id) = github()?;
    let label = var("CI_QUEUE_POOL_LABEL");
    let labels = canary_labels(&var("CI_QUEUE_CANARY_LABELS"))?;
    let run_ids = var("CI_QUEUE_CANARY_RUNS");
    let runs: Vec<u64> = serde_json::from_str(if run_ids.is_empty() { "[]" } else { &run_ids })
        .map_err(|_| "CI_QUEUE_CANARY_RUNS must contain an array of successful canary run IDs")?;
    let state = crate::paths::state(home);
    std::fs::create_dir_all(&state).map_err(|_| "cannot create queue pool refresh state")?;
    let _lock = pg_worker_core::lockfile::try_lock(&state.join("queue-pool-refresh.lock"))
        .map_err(|_| "cannot lock queue pool refresh")?
        .ok_or("queue pool refresh already running")?;
    let outcome =
        crate::ci_watch::github::bounded(std::time::Duration::from_secs(TTL as u64), || {
            refresh(&mut api, repo_id, &label, &labels, &runs, || {
                chrono::Utc::now().timestamp()
            })
        })?;
    println!(
        "{}",
        serde_json::json!({
            "item": ITEM, "run_id": var("GITHUB_RUN_ID"), "repository_id": repo_id,
            "state": outcome.pool, "unavailable_runner_ids": outcome.unavailable,
            "load_exclusions": outcome.excluded,
        })
    );
    if !outcome.unavailable.is_empty()
        || (var("CI_SELF_HOSTED") == "1"
            && outcome.pool.runners.is_empty()
            && outcome.excluded.is_empty())
    {
        eprintln!("queue pool refresh: a pinned canary runner is offline or missing, or the enabled pool has no enrollment");
        return Ok(1);
    }
    Ok(0)
}

/// Output the pool only for a merge-group candidate with complete same-repository provenance.
pub(super) fn select(event_path: &Path) -> Result<i32, String> {
    let now = chrono::Utc::now().timestamp();
    let choice = selection(event_path, now);
    let (label, reason) = choice.as_ref().map_or_else(
        |reason| (HOSTED, *reason),
        |(_, pool)| (pool.label.as_str(), "admitted_runner_online"),
    );
    report(now, "rust-spike".into(), label, reason);
    println!("{label}");
    Ok(0)
}

/// Write the placement and its reason to the selector log; stdout carries only what the workflow reads.
fn report(now: i64, job: Value, label: &str, reason: &str) {
    eprintln!(
        "{}",
        serde_json::json!({
            "item": ITEM, "at": now, "run_id": var("GITHUB_RUN_ID"),
            "attempt": var("GITHUB_RUN_ATTEMPT"), "head": var("GITHUB_SHA"), "job": job,
            "tier": if label == HOSTED { "hosted" } else { "self-hosted" }, "reason": reason,
        })
    );
    if reason == "no_admitted_runner_online" || reason == "stale_pool_record" {
        eprintln!("::warning title=Queue runner unavailable::{reason}");
    }
}

/// Validate readback and event coordinates before doing an authenticated candidate lookup.
fn selection(event_path: &Path, now: i64) -> Result<(Gh, Pool), &'static str> {
    if var("CI_SELF_HOSTED") != "1" {
        return Err("master_switch_off");
    }
    if var("GITHUB_EVENT_NAME") != "merge_group" {
        return Err("not_a_merge_group");
    }
    let (mut api, repo_id) = github().map_err(|_| "invalid_repository_context")?;
    let raw = var(POOL_VARIABLE);
    if raw.is_empty() {
        return Err("missing_pool_record");
    }
    let pool = serde_json::from_str::<Pool>(&raw).map_err(|_| "malformed_pool_record")?;
    pool.placement(repo_id, now)?;
    let body = std::fs::read(event_path).map_err(|_| "missing_merge_group_event")?;
    let event: Value = serde_json::from_slice(&body).map_err(|_| "invalid_merge_group_event")?;
    origin::candidate(&mut api, repo_id, &event)?;
    Ok((api, pool))
}

/// Instantiate the GitHub adapter from the Actions repository context.
fn github() -> Result<(Gh, u64), String> {
    let repo = var("GITHUB_REPOSITORY");
    let id = var("GITHUB_REPOSITORY_ID")
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0);
    if !repository_slug(&repo) {
        return Err("invalid GITHUB_REPOSITORY".into());
    }
    Ok((Gh { repo }, id.ok_or("invalid GITHUB_REPOSITORY_ID")?))
}

/// Read a GitHub or repository variable without printing its raw value.
fn var(name: &str) -> String {
    env::var(name).unwrap_or_default()
}
