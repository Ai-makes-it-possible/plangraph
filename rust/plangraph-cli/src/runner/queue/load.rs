//! Read queue runner load through the existing fleet capacity probe.
use pg_worker_core::{
    host_probe::{CpuHeadroom, HostProbe},
    host_profile::HostProfile,
    hosts::HostRegistry,
};
use serde::Serialize;
use std::{collections::BTreeMap, env, path::PathBuf, time::Instant};

/// Remote load sampling shares the publisher's deadline and returns its diagnostics.
#[derive(Default)]
pub(super) struct Sampling {
    pub(super) deadline: Option<Instant>,
    pub(super) notes: Vec<String>,
}

pub(super) struct LoadReading {
    load_per_cpu: f64,
    limit_per_cpu: f64,
}

impl LoadReading {
    /// Normalize the host's one-minute load using the fleet placement convention.
    pub(super) fn new(load1: Option<f64>, cpus: u64, limit_per_cpu: f64) -> Option<Self> {
        Some(Self {
            load_per_cpu: CpuHeadroom::new(load1, cpus, None)?.load_per_core,
            limit_per_cpu,
        })
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(super) enum LoadRejection {
    LoadUnavailable,
    HostOverloaded {
        load_per_cpu: f64,
        limit_per_cpu: f64,
    },
}

/// Only a host with a usable reading below its placement cutoff can accept queue jobs.
pub(super) fn rejection(reading: Option<&LoadReading>) -> Option<LoadRejection> {
    let Some(reading) = reading else {
        return Some(LoadRejection::LoadUnavailable);
    };
    (reading.load_per_cpu >= reading.limit_per_cpu).then_some(LoadRejection::HostOverloaded {
        load_per_cpu: reading.load_per_cpu,
        limit_per_cpu: reading.limit_per_cpu,
    })
}

/// Sample the computers behind `labels` through the site host list. `None` means that this
/// computer has no host list at all, so its refresh cannot judge load and must not act on it.
pub(super) fn read(
    labels: &[&str],
    sampling: &mut Sampling,
) -> Option<BTreeMap<String, LoadReading>> {
    let path = crate::site::config::resolve_hosts_path(&|name| env::var(name).ok())?;
    if !path.try_exists().unwrap_or(true) {
        return None;
    }
    Some(match HostRegistry::load(&path) {
        Ok(registry) => readings(registry, labels, &mut sampling.notes, |registry| {
            crate::fast_checks::fleet::load::registry_capacity_before(registry, sampling.deadline)
        }),
        Err(_) => {
            sampling.notes.push("the host list cannot be read".into());
            BTreeMap::new()
        }
    })
}

/// Resolve each enrollment label as a host list alias and sample each computer once.
pub(super) fn readings(
    mut registry: HostRegistry,
    labels: &[&str],
    notes: &mut Vec<String>,
    probe: impl FnOnce(&HostRegistry) -> Result<Vec<(String, Option<HostProbe>)>, String>,
) -> BTreeMap<String, LoadReading> {
    let mut hosts = BTreeMap::new();
    for &label in labels {
        match registry.resolve(label) {
            Some(host) => drop(hosts.insert(label, host.id.clone())),
            None => notes.push(format!("no host list entry has the alias {label}")),
        }
    }
    if hosts.is_empty() {
        return BTreeMap::new();
    }
    let local = registry.self_host();
    let local_id = local.id.clone();
    let checkout = local
        .repo("plangraph")
        .map_or_else(|| PathBuf::from("."), |repo| PathBuf::from(&repo.root));
    registry
        .hosts
        .retain(|host| host.id == local_id || hosts.values().any(|id| *id == host.id));
    let sampled: BTreeMap<_, _> = probe(&registry)
        .unwrap_or_else(|reason| {
            notes.push(reason);
            Vec::new()
        })
        .into_iter()
        .collect();
    hosts
        .into_iter()
        .filter_map(|(label, id)| {
            let probe = sampled.get(&id)?.as_ref()?;
            let limit = HostProfile::placement_cpu_threshold(&checkout, &id, None);
            Some((
                label.to_owned(),
                LoadReading::new(probe.load1, probe.cpus as u64, limit)?,
            ))
        })
        .collect()
}
