//! Read load counters and capacity over the configured fleet routes.

use super::{candidate, probe_capacity, remote_command, words, Candidate, PROBE_TIMEOUT};
use pg_worker_core::{
    host_command,
    host_load::{self, Counters},
    host_probe::HostProbe,
    hosts::HostRegistry,
};
use std::time::Instant;

/// None: the computer did not answer, or its spawner does not know the command yet.
fn read(host: &Candidate, cutoff: Instant) -> Option<Counters> {
    if host.route.is_none() {
        return Some(host_load::local());
    }
    let argv = words(&["pg-spawnd", "host-load"]);
    let mut command = remote_command(host, &argv, false).ok()?;
    let bytes = host_command::output_before(&mut command, PROBE_TIMEOUT, Some(cutoff)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Read the counters of the configured work hosts with one shared deadline.
pub fn registry_load(registry: &HostRegistry) -> Result<Vec<(String, Option<Counters>)>, String> {
    sample_registry(registry, None, read)
}

/// Read the capacity of configured fleet hosts with one shared deadline.
pub fn registry_capacity(
    registry: &HostRegistry,
) -> Result<Vec<(String, Option<HostProbe>)>, String> {
    registry_capacity_before(registry, None)
}

/// Cap the capacity probe by the caller's deadline when one is supplied.
pub(crate) fn registry_capacity_before(
    registry: &HostRegistry,
    deadline: Option<Instant>,
) -> Result<Vec<(String, Option<HostProbe>)>, String> {
    sample_registry(registry, deadline, probe_capacity)
}

/// Sample work hosts concurrently within both the probe and caller limits.
fn sample_registry<T: Send>(
    registry: &HostRegistry,
    deadline: Option<Instant>,
    read: fn(&Candidate, Instant) -> Option<T>,
) -> Result<Vec<(String, Option<T>)>, String> {
    let local = registry.self_host();
    let hosts: Vec<_> = registry
        .hosts
        .iter()
        .filter(|host| !host.inventory_only())
        .collect();
    if hosts.is_empty() {
        return Err("registry has no work hosts to sample".into());
    }
    let cutoff = Instant::now() + PROBE_TIMEOUT;
    let cutoff = deadline.map_or(cutoff, |deadline| cutoff.min(deadline));
    Ok(std::thread::scope(|scope| {
        let reads: Vec<_> = hosts
            .iter()
            .map(|host| {
                candidate(host, local, String::new(), None)
                    .map(|route| scope.spawn(move || read(&route, cutoff)))
            })
            .collect();
        hosts
            .iter()
            .zip(reads)
            .map(|(host, task)| {
                let sample = task.and_then(|task| task.join().ok().flatten());
                (host.id.clone(), sample)
            })
            .collect()
    }))
}
