//! Manual publication and deadline-limited renewal share the canary-backed publisher.
use super::{
    canary_labels, github, load::Sampling, refresh, repository_id, repository_slug, var, Gh, Pool,
    ITEM, POOL_LABEL_SETTING, POOL_VARIABLE, TTL,
};
use crate::ci_watch::github::{bounded, command};
use chrono::Utc;
use pg_worker_core::lockfile::{self, LockGuard};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

const CANARY_LABELS: &str = "CI_QUEUE_CANARY_LABELS";
const CANARY_RUNS: &str = "CI_QUEUE_CANARY_RUNS";
const TICK_LIMIT: Duration = Duration::from_secs(25);
const INCOMPLETE: &str = "a pinned canary runner is offline or missing, a load reading is missing, or the enabled pool has no enrollment";

/// Require the landing host to opt in with both canary settings and the shared label.
pub(crate) fn publisher_configured<'a>(get: impl Fn(&str) -> Option<&'a str>) -> bool {
    [POOL_LABEL_SETTING, CANARY_LABELS, CANARY_RUNS]
        .into_iter()
        .all(|key| get(key).is_some_and(|value| !value.trim().is_empty()))
}

/// Read the current Actions variable values from the same repository used for landing.
pub(crate) fn variable_list_args(repo: &str) -> [&str; 6] {
    ["variable", "list", "--repo", repo, "--json", "name,value"]
}

/// Decode a repository variable listing without disclosing values on errors.
pub(crate) fn variables(bytes: &[u8]) -> Result<BTreeMap<String, String>, String> {
    #[derive(Deserialize)]
    struct Variable {
        name: String,
        #[serde(default)]
        value: String,
    }
    let rows: Vec<Variable> =
        serde_json::from_slice(bytes).map_err(|_| "invalid GitHub repository variable list")?;
    Ok(rows.into_iter().map(|row| (row.name, row.value)).collect())
}

/// Publish a fresh authenticated pool view on explicit request.
pub(in crate::runner) fn publish(home: &Path) -> Result<i32, String> {
    let (mut api, repo_id) = github()?;
    let _lock = lock(home)?.ok_or("queue pool refresh already running")?;
    let mut sampling = Sampling::default();
    let outcome = bounded(Duration::from_secs(TTL as u64), || {
        reconcile(&mut api, repo_id, var, &mut sampling)
    });
    for note in sampling.notes {
        eprintln!("queue pool refresh: {note}");
    }
    let outcome = outcome?;
    println!("{}", record(repo_id, &outcome));
    let failed = outcome.failed(var("CI_SELF_HOSTED") == "1");
    if failed {
        eprintln!("queue pool refresh: {INCOMPLETE}");
    }
    Ok(i32::from(failed))
}

/// Renew an offer below half of its validity with a budget independent of landing.
pub(crate) fn refresh_due(
    home: &Path,
    env: &BTreeMap<String, String>,
    api: &mut Gh,
) -> Result<(), String> {
    let get = |key: &str| env.get(key).map(String::as_str);
    if !publisher_configured(get) {
        return Ok(());
    }
    let Some(_lock) = lock(home)? else {
        return Ok(());
    };
    if !repository_slug(&api.repo) {
        return Err("invalid landing repository".into());
    }
    let repo_id = repository_id(get("GITHUB_REPOSITORY_ID").unwrap_or_default())?;
    let deadline = Instant::now() + TICK_LIMIT;
    let mut sampling = Sampling {
        deadline: Some(deadline),
        ..Sampling::default()
    };
    let result = bounded(deadline.saturating_duration_since(Instant::now()), || {
        let listing = command("gh", &variable_list_args(&api.repo))?;
        let values = variables(listing.as_bytes())?;
        let now = Utc::now().timestamp();
        let fresh = values
            .get(POOL_VARIABLE)
            .and_then(|raw| serde_json::from_str::<Pool>(raw).ok())
            .is_some_and(|pool| {
                pool.repository_id == repo_id
                    && Some(pool.label.as_str()) == get(POOL_LABEL_SETTING)
                    && pool.canary_version == refresh::CANARY_VERSION
                    && pool.valid_window(now)
                    && pool.expires_at - now >= TTL / 2
            });
        if !fresh {
            let outcome = reconcile(
                api,
                repo_id,
                |key| get(key).unwrap_or_default().to_owned(),
                &mut sampling,
            )?;
            let record = record(repo_id, &outcome);
            if outcome.failed(get("CI_SELF_HOSTED") == Some("1")) {
                return Err(format!("{INCOMPLETE}, {record}"));
            }
            println!("{record}");
        }
        Ok(())
    });
    result.map_err(|error| {
        let reason = if Instant::now() >= deadline {
            "time limit reached".to_owned()
        } else {
            error
        };
        std::iter::once(reason)
            .chain(sampling.notes)
            .collect::<Vec<_>>()
            .join(", ")
    })
}

/// Hold the freshness read and the publication under the same lock as manual refresh.
fn lock(home: &Path) -> Result<Option<LockGuard>, String> {
    let state = crate::paths::state(home);
    std::fs::create_dir_all(&state).map_err(|_| "cannot create queue pool refresh state")?;
    lockfile::try_lock(&state.join("queue-pool-refresh.lock"))
        .map_err(|_| "cannot lock queue pool refresh".into())
}

/// Decode the publisher settings and reconcile the authenticated enrollments.
fn reconcile(
    api: &mut Gh,
    repo_id: u64,
    get: impl Fn(&str) -> String,
    sampling: &mut Sampling,
) -> Result<refresh::Observation, String> {
    let label = get(POOL_LABEL_SETTING);
    let labels = canary_labels(&get(CANARY_LABELS))?;
    let run_ids = get(CANARY_RUNS);
    let runs: Vec<u64> = serde_json::from_str(if run_ids.is_empty() { "[]" } else { &run_ids })
        .map_err(|_| "CI_QUEUE_CANARY_RUNS must contain an array of successful canary run IDs")?;
    refresh::refresh(api, repo_id, &label, &labels, &runs, sampling, || {
        Utc::now().timestamp()
    })
}

/// Record the published offer and the evidence behind its exclusions.
fn record(repo_id: u64, outcome: &refresh::Observation) -> serde_json::Value {
    serde_json::json!({
        "item": ITEM, "run_id": var("GITHUB_RUN_ID"), "repository_id": repo_id,
        "state": outcome.pool, "unavailable_runner_ids": outcome.unavailable,
        "load_exclusions": outcome.excluded, "load_judged": outcome.load_judged,
    })
}
