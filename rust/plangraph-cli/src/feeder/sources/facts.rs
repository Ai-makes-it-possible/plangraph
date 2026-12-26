//! Host capacity and quota observations used by one tick.
use super::*;
use crate::feeder::start_disk::{disk_limit, drives_here, DiskSample};
use std::path::PathBuf;

#[allow(clippy::too_many_arguments)]
/// Merge per-tick accounting and the available quota observation into the host sample.
pub(super) fn apply_facts(
    mut f: HostFacts,
    runs: &[Run],
    p: &Policy,
    now: i64,
    off: bool,
    local: Option<&str>,
    quota: Option<&Value>,
) -> Result<HostFacts, String> {
    if local.is_some_and(|local| !same_host(local, &f.host, p)) {
        return Err("facts_host_mismatch".into());
    }
    f.now = now;
    f.kill_switch = off;
    let occupying = runs
        .iter()
        .filter(|r| r.writer() && !r.writer_place_released && same_host(&r.host, &f.host, p));
    f.running_writers = occupying.clone().count();
    let unmeasured = occupying
        .filter(|r| r.started.is_none_or(|at| at >= f.observed_at as f64))
        .count() as u64;
    f.free_ram_bytes = f
        .free_ram_bytes
        .saturating_sub(p.ram_per_run_bytes.saturating_mul(unmeasured));
    if let Some(rows) = quota {
        f.quota_remaining_percent = super::quota::remaining(rows, now, p.quota_max_age_seconds)
            .or(f.quota_remaining_percent);
    }
    Ok(f)
}
pub(in crate::feeder) type LocalQuota = fn(&Env, &Path) -> Result<Value, String>;

#[derive(Debug)]
pub(in crate::feeder) struct TickFacts {
    pub outcome: FactsOutcome,
    pub windows: Vec<Value>,
    pub accounts: std::collections::BTreeMap<String, quota::AccountQuota>,
    pub writer_quota_rows: Option<Value>,
    pub supplied_quota: Option<f64>,
}

/// Collect live inputs with independent affirmative quota evidence and pool telemetry.
#[allow(clippy::too_many_arguments)]
pub(in crate::feeder) fn facts(
    env: &Env,
    repo: &Path,
    mut f: HostFacts,
    runs: &[Run],
    home: &Path,
    p: &Policy,
    local: Option<&str>,
    now: i64,
    off: bool,
    read_quota: LocalQuota,
    sample: DiskSample,
) -> Result<TickFacts, String> {
    check_source()?;
    let drives = drives_here(env, &f.host, runs, p, sample);
    check_source()?;
    f.free_disk_bytes = disk_limit(f.free_disk_bytes, drives)?;
    let center = env
        .get("PLANGRAPH_QUOTA_FACTS")
        .filter(|path| !path.is_empty())
        .map_or_else(
            || home.join(".config/plangraph/quota-facts.json"),
            PathBuf::from,
        );
    let supplied_quota = f.quota_remaining_percent;
    let local_rows = read_quota(env, repo).ok();
    check_source()?;
    let rows = quota::rows_for_host(
        local_rows.clone(),
        f.quota_remaining_percent,
        &center,
        now,
        p.quota_facts_max_age_seconds,
        p.quota_max_age_seconds,
    );
    let quota_rows = match &rows {
        Ok(rows) => rows.as_ref(),
        Err(quota::StaleQuota(_, partial)) => partial.as_ref(),
    };
    let accounts = quota_rows.map_or_else(Default::default, |rows| {
        quota::account_quota(rows, "codex", now, p.quota_max_age_seconds)
    });
    let windows = rows
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .map_or_else(Vec::new, |rows| {
            super::pool::pool_use_samples(
                rows,
                "codex",
                i128::from(now) * 1_000_000_000,
                p.quota_max_age_seconds,
            )
        });
    let writer_quota_rows = p
        .writer_models
        .iter()
        .any(|budget| budget.model != writer_order::native_model())
        .then(|| {
            // A native Codex reading can be local even when another pool is
            // published by the center. Compare the windows from both sources.
            let center_rows = if quota::native_reads_local(local_rows.as_ref(), supplied_quota) {
                match quota::rows_for_host(
                    None,
                    None,
                    &center,
                    now,
                    p.quota_facts_max_age_seconds,
                    p.quota_max_age_seconds,
                ) {
                    Ok(rows) | Err(quota::StaleQuota(_, rows)) => rows,
                }
            } else {
                quota_rows.cloned()
            };
            Value::Array(
                [center_rows, local_rows]
                    .into_iter()
                    .flatten()
                    .filter_map(|rows| match rows {
                        Value::Array(rows) => Some(rows),
                        _ => None,
                    })
                    .flatten()
                    .collect(),
            )
        });
    let outcome = finish_facts(f, runs, p, now, off, host_override(env).or(local), rows)?;
    Ok(TickFacts {
        outcome,
        windows,
        accounts,
        writer_quota_rows,
        supplied_quota,
    })
}

/// A missing observation preserves the sample and carries its quota diagnostic.
#[derive(Debug)]
pub(in crate::feeder) enum FactsOutcome {
    Ready(HostFacts),
    QuotaStale { reason: String, facts: HostFacts },
}

/// Keep the host facts usable even when quota completeness checks fail.
pub(super) fn finish_facts(
    sample: HostFacts,
    runs: &[Run],
    policy: &Policy,
    now: i64,
    off: bool,
    local: Option<&str>,
    quota: Result<Option<Value>, quota::StaleQuota>,
) -> Result<FactsOutcome, String> {
    match quota {
        Ok(rows) => apply_facts(sample, runs, policy, now, off, local, rows.as_ref())
            .map(FactsOutcome::Ready),
        Err(quota::StaleQuota(reason, _)) => {
            let facts = apply_facts(sample, runs, policy, now, off, local, None)?;
            Ok(FactsOutcome::QuotaStale { reason, facts })
        }
    }
}
