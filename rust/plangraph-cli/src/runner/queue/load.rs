//! Read queue runner load through the existing fleet capacity probe.
use pg_worker_core::{host_probe::CpuHeadroom, host_profile::HostProfile, hosts::HostRegistry};
use serde::Serialize;
use std::{collections::BTreeMap, env, path::PathBuf};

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

/// Resolve each enrollment label as a host registry alias and sample each computer once.
pub(super) fn read(labels: &[&str]) -> BTreeMap<String, LoadReading> {
    let Some(mut registry) = crate::site::config::resolve_hosts_path(&|name| env::var(name).ok())
        .and_then(|path| HostRegistry::load(&path).ok())
    else {
        return BTreeMap::new();
    };
    let hosts: BTreeMap<_, _> = labels
        .iter()
        .filter_map(|&label| Some((label, registry.resolve(label)?.id.clone())))
        .collect();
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
    let readings: BTreeMap<_, _> = crate::fast_checks::fleet::registry_capacity(&registry)
        .unwrap_or_default()
        .into_iter()
        .collect();
    hosts
        .into_iter()
        .filter_map(|(label, id)| {
            let probe = readings.get(&id)?.as_ref()?;
            let limit = HostProfile::placement_cpu_threshold(&checkout, &id, None);
            Some((
                label.to_owned(),
                LoadReading::new(probe.load1, probe.cpus as u64, limit)?,
            ))
        })
        .collect()
}
