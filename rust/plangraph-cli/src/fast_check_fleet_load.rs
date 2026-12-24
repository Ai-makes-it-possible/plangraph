//! The load counters of every registry host, over the same routes as the capacity probe.

use super::{candidate, remote_command, words, Candidate, PROBE_TIMEOUT};
use pg_worker_core::{
    host_command,
    host_load::{self, Counters},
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
                let counters = task.and_then(|task| task.join().ok().flatten());
                (host.id.clone(), counters)
            })
            .collect()
    }))
}
