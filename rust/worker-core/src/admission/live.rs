//! The fleet admission entry point and its read-only sweep.
mod transport;
pub use transport::{commit, local_probe, recheck, record_failure};

use super::{ledger, Capabilities, Choice, Demand, HostReading, Policy, Request, RunClass};
use crate::{
    host_probe::HostProbe,
    hosts::{HostEntry, HostRegistry, Role},
    run::record::valid_run_id,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    time::SystemTime,
};

/// An eligible registry host and any extra restrictions from the caller's placement policy.
pub struct Candidate<'a> {
    pub host: &'a HostEntry,
    pub last_resort: bool,
    pub memory_floor_mb: Option<u64>,
    pub require_windows_memory: bool,
}

/// Load the origin's typed registry with the same profile caps as genconfig.
pub fn registry(home: &Path) -> Result<HostRegistry, String> {
    let path = crate::host_projection::config_dir(home).join("hosts.json");
    registry_at(&path, home)
}

/// Load placement profiles for a caller with an explicit config directory.
pub fn registry_at(path: &Path, home: &Path) -> Result<HostRegistry, String> {
    let mut registry =
        crate::host_projection::read_file(path).map_err(|error| error.to_string())?;
    let mut errors = crate::hosts::apply_placement_profiles(&mut registry, home)?;
    let mut registry = HostRegistry::from_json_str(&registry.to_string())
        .map_err(|_| "fleet host registry unavailable or invalid")?;
    for host in &mut registry.hosts {
        host.placement_profile_error = errors.remove(&host.id);
    }
    Ok(registry)
}

/// A caller's live collection. Probes are shared across every class in the same sweep.
pub struct Fleet<'a> {
    state: &'a Path,
    registry: &'a HostRegistry,
    candidates: &'a [Candidate<'a>],
    checkout: Option<&'a Path>,
    readiness: Option<(&'a str, &'a Capabilities)>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Sweep {
    pub swept_at: u64,
    pub hosts: BTreeMap<String, SweepHost>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SweepHost {
    pub received_at_ms: Option<u64>,
    pub unknown_sweeps: u64,
    pub error: Option<String>,
}

struct Sample {
    received_at_ms: Option<u64>,
    probe: Option<HostProbe>,
    error: Option<String>,
}

pub struct Readings<'a> {
    fleet: &'a Fleet<'a>,
    samples: Vec<Sample>,
    now: u64,
    readiness_time: chrono::DateTime<chrono::Utc>,
}

impl<'a> Fleet<'a> {
    /// Bind transport, registry and state to the candidate set of this dispatch.
    pub fn new(
        state: &'a Path,
        registry: &'a HostRegistry,
        candidates: &'a [Candidate<'a>],
    ) -> Self {
        Self {
            state,
            registry,
            candidates,
            checkout: None,
            readiness: None,
        }
    }

    /// Measure the existing checkout a pinned session will use on each candidate.
    pub fn with_checkout(mut self, checkout: &'a Path) -> Self {
        self.checkout = Some(checkout);
        self
    }

    /// Use the origin's host-bound readiness when collecting target-side measurements.
    pub fn with_readiness(mut self, host: &'a str, readiness: &'a Capabilities) -> Self {
        self.readiness = Some((host, readiness));
        self
    }

    /// Collect fresh measurements concurrently, using the caller's clock on receipt.
    pub fn read(
        &self,
        local: impl Fn(&str) -> Option<HostProbe> + Sync,
    ) -> io::Result<Readings<'_>> {
        let self_id = &self.registry.self_host().id;
        let samples = std::thread::scope(|scope| {
            self.candidates
                .iter()
                .map(|candidate| {
                    let local = &local;
                    scope.spawn(move || {
                        let host = candidate.host;
                        let probe = if &host.id == self_id {
                            local(&host.id)
                        } else {
                            transport::remote(host, self.checkout)
                        };
                        Sample::received(&host.id, probe, unix_ms().ok())
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|thread| {
                    thread.join().unwrap_or_else(|_| Sample {
                        received_at_ms: None,
                        probe: None,
                        error: Some("unknown: placement probe worker failed".into()),
                    })
                })
                .collect::<Vec<_>>()
        });
        let readiness_time = chrono::Utc::now();
        Ok(Readings {
            fleet: self,
            samples,
            now: readiness_time
                .timestamp()
                .try_into()
                .map_err(io::Error::other)?,
            readiness_time,
        })
    }
}

impl Sample {
    /// A fresh reply must match the destination and have a plausible source timestamp.
    fn received(id: &str, probe: Option<HostProbe>, receive: Option<u64>) -> Self {
        let received_at_ms = probe.as_ref().and(receive);
        let error = match (&probe, received_at_ms) {
            (None, _) => Some("unknown: host unreachable".into()),
            (Some(probe), _) if probe.host_id != id => Some("unknown: probe host mismatch".into()),
            (Some(probe), Some(received)) if probe.ts_ms.abs_diff(received) > 30_000 => Some(
                format!("unknown: clock skew {} ms", probe.ts_ms.abs_diff(received)),
            ),
            (_, None) => Some("unknown: caller clock".into()),
            (Some(probe), _) => probe.pressure_error.clone(),
        };
        Self {
            received_at_ms,
            probe,
            error,
        }
    }
}

impl Readings<'_> {
    /// Produce a frozen request from the observations and current readiness evidence.
    pub fn request(&self, class: RunClass) -> Request {
        Request {
            now: self.now,
            class,
            // The live row overrides the seed with that host's own ramp.
            demand: Demand {
                mem_mb: 1,
                cores: 1.0,
            },
            hosts: self
                .fleet
                .candidates
                .iter()
                .zip(&self.samples)
                .map(|(candidate, sample)| self.reading(candidate, sample, class))
                .collect(),
            reservations: Vec::new(),
            policy: Policy {
                tie_order: self
                    .fleet
                    .candidates
                    .iter()
                    .map(|entry| entry.host.id.clone())
                    .collect(),
                ..Policy::default()
            },
            last_host: None,
            cpu_closed_hosts: BTreeSet::new(),
            completed_runs: Vec::new(),
            oom_runs: Vec::new(),
        }
    }

    /// A sweep tracks missing evidence without supplying data to the next admission.
    pub fn sweep(&self, previous: Option<&Sweep>) -> Sweep {
        let hosts = self
            .fleet
            .candidates
            .iter()
            .zip(&self.samples)
            .map(|(c, sample)| {
                let id = &c.host.id;
                let error = sample.error.clone().or_else(|| {
                    let probe = sample.probe.as_ref()?;
                    if probe.work_free_bytes.is_none() {
                        return Some("unknown: work disk free bytes".into());
                    }
                    if c.host.roles.contains(&Role::Implement) && probe.cargo_free_bytes.is_none() {
                        return Some("unknown: cargo disk free bytes".into());
                    }
                    self.capabilities(id, sample).err()
                });
                let prior = previous.and_then(|sweep| sweep.hosts.get(id));
                let unknown_sweeps = if error.is_some() {
                    prior.map_or(1, |row| row.unknown_sweeps.saturating_add(1))
                } else {
                    0
                };
                (
                    id.clone(),
                    SweepHost {
                        received_at_ms: sample.received_at_ms,
                        unknown_sweeps,
                        error,
                    },
                )
            })
            .collect();
        Sweep {
            swept_at: self.now,
            hosts,
        }
    }

    /// Use the same readiness evidence for the sweep and every role's request.
    fn capabilities(&self, host: &str, sample: &Sample) -> Result<Capabilities, String> {
        let cargo = sample.probe.as_ref().and_then(|probe| probe.cargo_tools_ok);
        if let Some((_, ready)) = self.fleet.readiness.filter(|(id, _)| *id == host) {
            ready.fresh(self.now, true)?;
            let mut ready = ready.clone();
            ready.cargo_tools_ok = cargo.or(ready.cargo_tools_ok);
            return Ok(ready);
        }
        super::readiness::live_capabilities(self.fleet.state, host, cargo, self.readiness_time)
    }

    /// Translate transport, capabilities and the coordinator's hold to a placement reading.
    fn reading(&self, candidate: &Candidate<'_>, sample: &Sample, class: RunClass) -> HostReading {
        let host = candidate.host;
        let capabilities = self.capabilities(&host.id, sample);
        let role = role(class);
        let ramp = class.seed(&host.warmup, 1.0);
        let remote = host.id != self.fleet.registry.self_host().id;
        let placement_open = ramp.is_some()
            && (host.roles.contains(&role)
                || class.session() && host.roles.contains(&Role::Orchestrate))
            && (!class.session() || host.caps.max_sessions > 0)
            && (!remote || host.remote_placement || class.session());
        let mut reading = HostReading {
            host: host.id.clone(),
            host_class: host.class,
            ts: sample.received_at_ms.unwrap_or(0) / 1000,
            reachable: sample.probe.is_some(),
            probe_error: host
                .placement_profile_error
                .clone()
                .or_else(|| sample.error.clone()),
            placement_open,
            controller: host.orchestration_only,
            placement_fallback: candidate.last_resort || host.placement_fallback,
            mem_total_mb: None,
            mem_available_mb: None,
            mem_floor_mb: host
                .caps
                .mem_floor_mb
                .max(candidate.memory_floor_mb.unwrap_or(0)),
            ramp_mb: ramp.map(|d| d.mem_mb),
            cpus: None,
            load1: None,
            load5: None,
            swap_used_mb: None,
            swap_total_mb: None,
            swap_in_pages_per_s: None,
            psi_mem_avg10: None,
            psi_cpu_avg10: None,
            psi_io_avg10: None,
            work_free_bytes: None,
            cargo_free_bytes: None,
            cargo_slots_free: None,
            work_drive: None,
            cargo_drive: None,
            work_floor_bytes: None,
            min_free_gb: host.caps.min_free_gb,
            max_load_per_core: host.caps.max_load_per_core,
            writers_running: None,
            writer_places: None,
            live: true,
            top_rss: None,
            readiness_refusal: capabilities.as_ref().err().cloned(),
            capabilities: capabilities.ok(),
            release: sample
                .probe
                .as_ref()
                .and_then(|probe| probe.release.clone()),
            running_writers: None,
            writer_occupancy_refusal: None,
        };
        if let Some(probe) = &sample.probe {
            reading.mem_total_mb = Some(probe.mem_total_mb);
            reading.mem_available_mb = if candidate.require_windows_memory {
                probe
                    .windows_free_mb
                    .map(|free| free.min(probe.mem_available_mb))
            } else {
                Some(probe.mem_available_mb)
            };
            reading.cpus = Some(probe.cpus);
            reading.load1 = probe.load1;
            reading.load5 = probe.load5;
            reading.swap_used_mb = probe.swap_total_mb.checked_sub(probe.swap_free_mb);
            reading.swap_total_mb = Some(probe.swap_total_mb);
            reading.swap_in_pages_per_s = probe.swap_in_pages_per_s;
            reading.psi_mem_avg10 = probe.psi_mem_avg10;
            reading.psi_cpu_avg10 = probe.psi_cpu_avg10;
            reading.psi_io_avg10 = probe.psi_io_avg10;
            reading.work_free_bytes = probe.work_free_bytes;
            reading.cargo_free_bytes = probe.cargo_free_bytes;
            reading.work_drive.clone_from(&probe.work_drive);
            reading.cargo_drive.clone_from(&probe.cargo_drive);
            reading.work_floor_bytes = probe.work_floor_bytes;
            reading.writers_running = probe.writers_running;
            reading.writer_places = probe.writer_places;
        }
        reading.apply_worker_hold(self.fleet.state);
        reading
    }
}

/// The managed workload eligibility field in the host registry.
fn role(class: RunClass) -> Role {
    match class {
        RunClass::Writer => Role::Implement,
        RunClass::Reviewer | RunClass::ReviewerBuild => Role::Review,
        RunClass::Research => Role::Research,
        _ => Role::Session,
    }
}

/// Collect and judge one dispatch. A run ID reserves capacity and logs the choice, including queues.
pub fn place(
    fleet: &Fleet<'_>,
    class: RunClass,
    run_id: Option<&str>,
    local: impl Fn(&str) -> Option<HostProbe> + Sync,
    extra_log: Option<&Path>,
) -> io::Result<Choice> {
    if run_id.is_some_and(|id| !valid_run_id(id)) {
        return Err(io::Error::other("invalid placement run id"));
    }
    let mut request = fleet.read(local)?.request(class);
    let Some(run_id) = run_id else {
        return ledger::preview(fleet.state, &mut request);
    };
    commit(fleet.state, request, run_id, extra_log)
}

/// Compute a wall-clock timestamp in the same units as the remote probe.
fn unix_ms() -> io::Result<u64> {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis()
        .try_into()
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests;
