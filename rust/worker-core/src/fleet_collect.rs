//! One observation of each writer host supplies both durable fleet projections.
mod local;
mod publication;
mod route;

pub use local::collect_local;
pub use route::{peer, readiness};

use self::publication::CollectedHost;
use crate::{
    admission::{self, Capabilities, Demand, HostReading, RunClass},
    fleet_series::{self, Rss, Sample},
    host_probe::HostProbe,
    hosts::{HostEntry, HostRegistry, Role},
    run::record_io::ensure_private_dir,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// One physical probe and its accompanying observations.
#[derive(Debug, Deserialize, Serialize)]
pub struct Observation {
    pub probe: HostProbe,
    pub swap_in_pages_per_s: Option<f64>,
    pub disk_pct: Option<f64>,
    pub runs: u64,
    pub ready: u64,
    /// Active records holding writer places, absent when the inventory is incomplete.
    #[serde(default)]
    pub running_writers: Option<u64>,
    /// The run record that prevented the sampler from verifying writer occupancy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer_inventory_error: Option<String>,
    pub sessions: BTreeSet<String>,
    pub oom_kill: Option<u64>,
    pub top_rss: Vec<Rss>,
}

/// Peer snapshot with optional evidence from the state filesystem.
#[derive(Debug, Deserialize, Serialize)]
pub struct Snapshot {
    #[serde(flatten)]
    observation: Observation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state_disk_free_bytes: Option<u64>,
}

impl From<Observation> for Snapshot {
    /// Carry the original observation when no state filesystem bytes were measured.
    fn from(observation: Observation) -> Self {
        Self {
            observation,
            state_disk_free_bytes: None,
        }
    }
}

/// Placement capabilities and disk capacity from the existing host-ready report.
#[derive(Debug)]
pub struct Readiness {
    pub capabilities: Capabilities,
    pub work_free_bytes: Option<u64>,
    pub cargo_free_bytes: Option<u64>,
}

/// A placement projection paired with the original sweep time at full precision.
#[derive(Debug)]
pub struct CheckedReadiness {
    reading: Readiness,
    checked_at: Duration,
}

/// Use the same state overrides as placement readers.
pub fn state_path(home: &Path, lookup: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let env = |name| {
        lookup(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    env("PLANGRAPH_SPAWN_STATE")
        .or_else(|| env("XDG_STATE_HOME").map(|path| path.join("plangraph")))
        .unwrap_or_else(|| home.join(".local/state/plangraph"))
}

/// Current timestamp for file freshness and observation reporting.
pub fn now() -> u64 {
    precise_now().as_secs()
}

/// Wall-clock time for readiness validation and publication.
pub fn precise_now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Include registered writer hosts and computers serving a worker deployment role.
pub fn workers(registry: &HostRegistry) -> impl Iterator<Item = &HostEntry> {
    registry.hosts.iter().filter(|host| {
        !host.inventory_only()
            && (host.roles.contains(&Role::Implement)
                || has_deploy_role(host, "worker")
                || has_deploy_role(host, "wsl"))
    })
}

/// Match a deployment role token in the registry projection.
fn has_deploy_role(host: &HostEntry, role: &str) -> bool {
    host.env.get("PG_HOST_ROLES").is_some_and(|roles| {
        roles
            .split(|c: char| c == ',' || c.is_whitespace())
            .any(|value| value == role)
    })
}

/// Publish a round supplied with whole-second evidence.
pub fn publish<T: Into<Snapshot>>(
    state: &Path,
    registry: &HostRegistry,
    clock: impl Fn() -> u64,
    read: impl Fn(&HostEntry) -> io::Result<T> + Sync,
    ready: impl Fn(&HostEntry) -> Result<Readiness, String> + Sync,
) -> io::Result<()> {
    publish_checked(
        state,
        registry,
        || Duration::from_secs(clock()),
        read,
        |host| {
            let reading = ready(host)?;
            Ok(CheckedReadiness {
                checked_at: Duration::from_secs(reading.capabilities.checked_at),
                reading,
            })
        },
    )
}

/// Serialize each collection round and reevaluate readiness at publication.
pub fn publish_checked<T: Into<Snapshot>>(
    state: &Path,
    registry: &HostRegistry,
    clock: impl Fn() -> Duration,
    read: impl Fn(&HostEntry) -> io::Result<T> + Sync,
    ready: impl Fn(&HostEntry) -> Result<CheckedReadiness, String> + Sync,
) -> io::Result<()> {
    let dir = state.join("fleet");
    ensure_private_dir(&dir)?;
    let _guard = crate::lockfile::try_lock(&dir.join("collect.lock"))
        .map_err(io::Error::other)?
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "fleet collector already running")
        })?;
    let results = std::thread::scope(|scope| {
        workers(registry)
            .map(|host| {
                (
                    host,
                    scope.spawn(|| {
                        read(host).and_then(|row| {
                            let row: Snapshot = row.into();
                            // A peer may name itself by an alias its registry entry lists.
                            if registry
                                .resolve(&row.observation.probe.host_id)
                                .is_some_and(|named| named.id == host.id)
                            {
                                Ok((row, ready(host)))
                            } else {
                                Err(io::Error::other("host reading identity mismatch"))
                            }
                        })
                    }),
                )
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(host, job)| (host, job.join().expect("fleet read panicked")))
            .collect::<Vec<_>>()
    });
    let now = clock().as_secs();
    let mut hosts = Vec::new();
    let mut history_errors = Vec::new();
    for (host, observation) in results {
        let mut checked_at = None;
        let (mut sample, mut reading, error) = match observation {
            Ok((row, readiness)) => {
                let ts = row.observation.probe.ts_ms / 1000;
                match admission::reading_age(now, ts) {
                    Ok(()) => {
                        let readiness = readiness.map(|ready| {
                            checked_at = Some(ready.checked_at);
                            ready.reading
                        });
                        let (sample, reading) = project(host, row, readiness);
                        (sample, reading, None)
                    }
                    Err(reason) => (
                        unavailable_sample(host, now),
                        HostReading {
                            ts,
                            reachable: true,
                            ..empty_reading(host, ts)
                        },
                        Some(reason),
                    ),
                }
            }
            Err(error) => (
                unavailable_sample(host, now),
                empty_reading(host, now),
                Some(error.to_string()),
            ),
        };
        reading.observation_error = error;
        let history_error = fleet_series::append_minute(&dir, &mut sample)
            .err()
            .map(|error| format!("{} history: {error}", host.id));
        history_errors.extend(history_error.iter().cloned());
        hosts.push(CollectedHost {
            reading,
            checked_at,
            runs: sample.reachable.then_some(sample.runs),
            ready: sample.reachable.then_some(sample.ready),
            history_error,
        });
    }
    // Identical registry snapshots need the same seed on every collecting worker.
    let demand = workers(registry)
        .filter_map(|host| RunClass::Writer.seed(&host.warmup, 1.0))
        .max_by_key(|demand| demand.mem_mb)
        .unwrap_or(Demand {
            mem_mb: 4096,
            cores: 1.0,
        });
    publication::write(state, &clock, demand, &mut hosts)?;
    let local = registry.self_host();
    if let Some(host) = hosts
        .iter()
        .find(|host| host.reading.host == local.id && host.reading.observation_error.is_none())
    {
        if let Err(error) = crate::settings_receipt::write_placement(
            state,
            &local.id,
            now,
            host.reading.mem_floor_mb,
            local.writer_capacity(),
        ) {
            eprintln!("placement settings receipt: {}", error.kind());
        }
    }
    if history_errors.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(history_errors.join("; ")))
    }
}

/// Project shared metrics from the probe once, preserving nulls and the original sample time.
fn project(
    host: &HostEntry,
    snapshot: Snapshot,
    readiness: Result<Readiness, String>,
) -> (Sample, HostReading) {
    let row = snapshot.observation;
    let (readiness, readiness_refusal) = match readiness {
        Err(reason) => (None, Some(reason)),
        Ok(ready) => (Some(ready), None),
    };
    let probe = row.probe;
    let ts = probe.ts_ms / 1000;
    let swap_used = probe.swap_total_mb.checked_sub(probe.swap_free_mb);
    let sample = Sample {
        host: host.id.clone(),
        ts,
        cpu_load: probe.load1,
        mem_avail_mb: Some(probe.mem_available_mb),
        swap_used_mb: swap_used,
        psi_mem_avg10: probe.psi_mem_avg10,
        disk_pct: row.disk_pct,
        cores: probe.cpus,
        runs: row.runs,
        ready: row.ready,
        sessions: row.sessions,
        oom_kill: row.oom_kill,
        top_rss: row.top_rss,
        reachable: true,
        ..Sample::default()
    };
    let writer_occupancy_refusal = row.running_writers.is_none().then(|| {
        let reason = row
            .writer_inventory_error
            .as_deref()
            .unwrap_or("sample did not report a count");
        format!("unknown: writer occupancy ({reason})")
    });
    let mut reading = HostReading {
        reachable: true,
        placement_open: writer_occupancy_refusal.is_none(),
        running_writers: row.running_writers,
        writer_occupancy_refusal,
        mem_total_mb: Some(probe.mem_total_mb),
        mem_available_mb: sample.mem_avail_mb,
        cpus: Some(sample.cores),
        load1: sample.cpu_load,
        load5: probe.load5,
        swap_used_mb: sample.swap_used_mb,
        swap_total_mb: Some(probe.swap_total_mb),
        swap_in_pages_per_s: row.swap_in_pages_per_s,
        psi_mem_avg10: sample.psi_mem_avg10,
        psi_cpu_avg10: probe.psi_cpu_avg10,
        state_disk_free_bytes: readiness.as_ref().and(snapshot.state_disk_free_bytes),
        work_free_bytes: readiness.as_ref().and_then(|ready| ready.work_free_bytes),
        cargo_free_bytes: readiness.as_ref().and_then(|ready| ready.cargo_free_bytes),
        capabilities: readiness.map(|ready| ready.capabilities),
        readiness_refusal,
        top_rss: Some(sample.top_rss.clone()),
        ..empty_reading(host, ts)
    };
    reading.apply_writer_capacity(host.writer_capacity());
    (sample, reading)
}

/// Keep a missing observation distinct from an idle host.
fn unavailable_sample(host: &HostEntry, ts: u64) -> Sample {
    Sample {
        host: host.id.clone(),
        ts,
        ..Sample::default()
    }
}

/// Supply policy fields from the registry even when all measurements are absent.
fn empty_reading(host: &HostEntry, ts: u64) -> HostReading {
    HostReading {
        host: host.id.clone(),
        host_class: host.class,
        ts,
        placement_open: host.writer_capacity() > 0,
        controller: host.orchestration_only,
        placement_fallback: host.placement_fallback,
        mem_floor_mb: host.caps.mem_floor_mb,
        ..HostReading::default()
    }
}
