//! Capacity limits from the host profile and build queue.
use super::Limits;
use crate::feeder::{canonical_host, same_host, Policy, Run};
use pg_worker_core::{cargo_pool, fleet_series::valid_host, host_profile::HostProfile};
use std::path::Path;

/// Read this host's trusted profile and count current waiters on its build pool.
pub(in crate::feeder) fn live_limits(
    repo: &Path,
    host: &str,
    policy: &Policy,
    runs: &[Run],
) -> Result<(Limits, Option<HostProfile>), String> {
    let id = canonical_host(host, policy);
    if !valid_host(&id) {
        return Err("invalid capacity profile host".into());
    }
    let path = repo.join("configuration/hosts").join(format!("{id}.toml"));
    let profile = match std::fs::read_to_string(path) {
        Ok(data) => {
            let profile = HostProfile::parse(&data)?;
            if profile.host != id {
                return Err("capacity profile host mismatch".into());
            }
            Some(profile)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("capacity profile unreadable: {}", error.kind())),
    };
    let build_queue_depth = runs
        .iter()
        .filter(|run| {
            waiting_for_build(run)
                && same_host(
                    run.capacity_wait["host"].as_str().unwrap_or(&run.host),
                    host,
                    policy,
                )
        })
        .count();
    let limits = Limits {
        writer_ceiling: profile
            .as_ref()
            .and_then(HostProfile::writer_limit)
            .map(|n| n as usize),
        build_queue_depth,
        build_queue_limit: Some(
            profile
                .as_ref()
                .and_then(|p| p.pool_slots)
                .map_or_else(cargo_pool::slot_limit, |n| n as usize),
        ),
    };
    Ok((limits, profile))
}

/// Count live demand for a build lease, excluding review, disk, and CI waits.
fn waiting_for_build(run: &Run) -> bool {
    run.writer()
        && run.writer_place_released
        && matches!(
            run.capacity_wait["phase"].as_str(),
            Some("cargo" | "fast-checks" | "pre-review-checks")
        )
        && run.capacity_wait["reason"].as_str().is_some_and(|reason| {
            reason.starts_with("fast_checks_busy")
                || matches!(
                    reason,
                    "cargo pool slots are busy"
                        | "cargo lease unavailable"
                        | "CargoLeaseTimeout"
                        | "cache lease held"
                )
                || reason.contains("cargo_lease_timeout")
                || reason.contains("the run's cargo target is held by another process")
        })
}
