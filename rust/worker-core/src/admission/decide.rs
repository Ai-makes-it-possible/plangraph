use super::{
    reading::{disk_headroom, nonnegative, volume_name},
    reading_age, Demand, HostReading, RunClass,
};
use crate::{fleet_series::valid_host, slots::effective_free_mb_from_promises};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod cpu;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Policy {
    pub controller_mem_mb: u64,
    pub controller_cores: f64,
    pub strict_load: f64,
    pub loose_load: f64,
    pub writer_load: f64,
    pub max_psi_cpu: f64,
    pub max_psi_io: f64,
    pub max_psi_mem: f64,
    pub max_swap_in: f64,
    pub work_floor_bytes: u64,
    pub cargo_floor_bytes: u64,
    pub require_cargo_slot: bool,
    pub tie_order: Vec<String>,
    pub cpu_watermarks: super::Watermarks,
    pub release_contract: super::release::ReleaseContract,
}

impl Default for Policy {
    fn default() -> Self {
        let disk = crate::disk_hygiene::Thresholds::default().alarm_free_bytes;
        Self {
            controller_mem_mb: 6144,
            controller_cores: 2.0,
            strict_load: 0.85,
            loose_load: 2.0,
            writer_load: 0.85,
            max_psi_cpu: 40.0,
            max_psi_io: 40.0,
            max_psi_mem: 10.0,
            max_swap_in: 200.0,
            work_floor_bytes: disk,
            cargo_floor_bytes: disk,
            require_cargo_slot: false,
            tie_order: Vec::new(),
            cpu_watermarks: super::Watermarks::default(),
            release_contract: super::release::ReleaseContract::default(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Reservation {
    pub host: String,
    pub created_at: u64,
    pub demand: Demand,
    #[serde(default)]
    pub writer: bool,
    #[serde(default)]
    pub rss_mb: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    pub now: u64,
    pub class: RunClass,
    pub demand: Demand,
    pub hosts: Vec<HostReading>,
    #[serde(default)]
    pub reservations: Vec<Reservation>,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default)]
    pub last_host: Option<String>,
    #[serde(default)]
    pub cpu_closed_hosts: BTreeSet<String>,
    #[serde(default)]
    pub completed_runs: Vec<super::learn::CompletedRun>,
    #[serde(default)]
    pub oom_runs: Vec<super::learn::OomRun>,
}

impl Request {
    pub(crate) fn demand_on(&self, host: &HostReading) -> Demand {
        let learned = super::learn::demand(
            Demand {
                mem_mb: host.ramp_mb.unwrap_or(self.demand.mem_mb),
                ..self.demand
            },
            &self.completed_runs,
            self.class,
            host.host_class,
            self.now,
        );
        super::learn::apply_recent_oom(
            learned,
            &self.oom_runs,
            self.class,
            host.host_class,
            self.now,
        )
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Refusal {
    pub host: String,
    pub reason: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Choice {
    pub host: Option<String>,
    pub reason: String,
    pub free_mb: Option<u64>,
    pub refusals: Vec<Refusal>,
    pub observations: BTreeMap<String, String>,
    /// The readings every host was judged on, refused hosts included.
    pub inputs: BTreeMap<String, String>,
    pub cpu_closed_hosts: BTreeSet<String>,
    /// Admitted hosts in placement order, with the hysteresis-selected winner first.
    pub ranking: Vec<String>,
}

struct Fit {
    ram_headroom: u64,
    load_per_core: f64,
    work_headroom: u64,
    behind: u64,
    free_mb: u64,
    detail: String,
}

/// Apply the workload's resource and readiness gates to one sampled host.
fn resources(
    host: &HostReading,
    request: &Request,
    cpu_closed: &mut BTreeSet<String>,
) -> Result<Fit, String> {
    let policy = &request.policy;
    let class = request.class;
    let demand = request.demand_on(host);
    if let Some(reason) = &host.probe_error {
        return Err(reason.clone());
    }
    if !host.reachable {
        return Err("unknown: host unreachable".into());
    }
    if !host.placement_open {
        return Err(host
            .writer_occupancy_refusal
            .as_deref()
            .unwrap_or("placement closed")
            .into());
    }
    if host.controller && class.heavy() {
        return Err("heavy command refused on controller".into());
    }
    let behind = if host.local_seat {
        0
    } else {
        host.require_release(policy.release_contract, request.now)?
    };
    reading_age(request.now, host.ts)?;
    if !host.local_seat {
        if let Some(reason) = &host.readiness_refusal {
            return Err(reason.clone());
        }
    }
    if host.live && host.work_free_bytes.is_none() && !host.defer_work_disk {
        return Err("unknown: work disk free bytes".into());
    }
    if !host.local_seat {
        host.capabilities
            .as_ref()
            .ok_or("unknown: readiness")?
            .require(class, request.now, host.live)?;
    }
    let total = host
        .mem_total_mb
        .filter(|&n| n > 0)
        .ok_or("unknown: total memory")?;
    let available = host
        .mem_available_mb
        .filter(|&n| n <= total)
        .ok_or("unknown: available memory")?;
    let live: Vec<_> = request
        .reservations
        .iter()
        .filter(|r| {
            r.host == host.host
                && r.rss_mb < r.demand.mem_mb
                && request
                    .now
                    .checked_sub(r.created_at)
                    .is_some_and(|age| age < super::reading::MAX_AGE_S)
        })
        .collect();
    let reserved = host.controller && !class.session();
    let mem_reserve = if reserved {
        policy.controller_mem_mb
    } else {
        0
    };
    let effective = effective_free_mb_from_promises(
        available,
        live.iter().map(|r| (r.demand.mem_mb, r.rss_mb)),
    );
    let need = host
        .mem_floor_mb
        .saturating_add(mem_reserve)
        .saturating_add(demand.mem_mb);
    let headroom = effective
        .checked_sub(need)
        .ok_or_else(|| format!("mem {effective} MiB < need {need} MiB"))?;

    let controller_cores = if reserved {
        policy.controller_cores
    } else {
        0.0
    };
    let promised = live.iter().map(|r| r.demand.cores).sum::<f64>();
    let cpu = cpu::headroom(
        host,
        request,
        cpu_closed,
        demand.cores,
        promised + controller_cores,
    )?;
    let swap_in = nonnegative(host.swap_in_pages_per_s, "swap-in rate")?;
    let psi_mem = nonnegative(host.psi_mem_avg10, "memory pressure")?;
    if swap_in > policy.max_swap_in || psi_mem > policy.max_psi_mem {
        return Err(format!(
            "swap-in {swap_in:.2} pages/s, memory pressure {psi_mem:.2}"
        ));
    }
    host.require_swap_headroom()?;
    let host_disk_floor = host.min_free_gb.unwrap_or(0).saturating_mul(1 << 30);
    let (work, work_detail) = if host.defer_work_disk {
        (0, "work disk deferred to destination admission".into())
    } else {
        let work = disk_headroom(
            host.work_free_bytes,
            policy
                .work_floor_bytes
                .max(host.work_floor_bytes.unwrap_or(0))
                .max(host_disk_floor),
            "work",
            host.work_drive.as_deref(),
        )?;
        (
            work,
            format!("work free {} bytes", host.work_free_bytes.unwrap()),
        )
    };
    // Older frozen writer requests did not require a Cargo reading. Live writer starts do.
    if class.builds() || class.needs_cargo() && (host.live || host.cargo_free_bytes.is_some()) {
        if host.cargo_slots_free == Some(0)
            || (policy.require_cargo_slot && host.cargo_slots_free.is_none())
        {
            return Err("cargo slot unavailable".into());
        }
        disk_headroom(
            host.cargo_free_bytes,
            policy.cargo_floor_bytes.max(host_disk_floor),
            "cargo",
            host.cargo_drive.as_deref(),
        )?;
    }
    let lag = if behind == 0 {
        String::new()
    } else {
        format!("; behind by {behind}")
    };
    Ok(Fit {
        ram_headroom: headroom,
        load_per_core: cpu.load_per_core,
        work_headroom: work,
        behind,
        free_mb: available,
        detail: format!(
            "admitted: {headroom} MiB after demand; {}; {work_detail}{lag}",
            cpu.description
        ),
    })
}

/// Evaluate a frozen reading and already committed reservations. This call performs no I/O.
pub fn decide(request: &Request) -> Result<Choice, &'static str> {
    let p = &request.policy;
    if !p.cpu_watermarks.valid()
        || !request.demand.valid()
        || request.reservations.iter().any(|r| !r.demand.valid())
        || ![
            p.controller_cores,
            p.strict_load,
            p.loose_load,
            p.writer_load,
            p.max_psi_cpu,
            p.max_psi_io,
            p.max_psi_mem,
            p.max_swap_in,
        ]
        .into_iter()
        .all(|n| n.is_finite() && n > 0.0)
    {
        return Err("invalid placement demand or policy");
    }
    let mut seen = BTreeSet::new();
    let mut observations = BTreeMap::new();
    let mut inputs = BTreeMap::new();
    let mut cpu_closed_hosts = request.cpu_closed_hosts.clone();
    let mut refusals = Vec::new();
    let mut fits = Vec::new();
    for host in &request.hosts {
        if !valid_host(&host.host) || !seen.insert(&host.host) {
            return Err("invalid or duplicate placement host");
        }
        inputs.insert(host.host.clone(), host.inputs());
        match resources(host, request, &mut cpu_closed_hosts) {
            Ok(fit) => {
                observations.insert(host.host.clone(), fit.detail.clone());
                fits.push((host, fit));
            }
            Err(reason) => refusals.push(Refusal {
                host: host.host.clone(),
                reason,
            }),
        }
    }
    let tier = |host: &HostReading| {
        if request.class.session() {
            (host.placement_fallback, !host.controller)
        } else {
            (host.controller, host.placement_fallback)
        }
    };
    let order = |host: &HostReading| {
        p.tie_order
            .iter()
            .position(|id| id == &host.host)
            .unwrap_or(usize::MAX)
    };
    fits.sort_by(|(a, left), (b, right)| {
        tier(a)
            .cmp(&tier(b))
            .then_with(|| right.ram_headroom.cmp(&left.ram_headroom))
            .then_with(|| left.load_per_core.total_cmp(&right.load_per_core))
            .then_with(|| right.work_headroom.cmp(&left.work_headroom))
            .then_with(|| left.behind.cmp(&right.behind))
            .then_with(|| order(a).cmp(&order(b)))
            .then_with(|| a.host.cmp(&b.host))
    });
    refusals.sort_by(|a, b| a.host.cmp(&b.host));
    let best = fits.first().map(|(host, fit)| {
        fits.iter()
            .find(|(other, alt)| {
                tier(host) == tier(other)
                    && alt.behind <= fit.behind
                    && !host.live
                    && !other.live
                    && alt.ram_headroom >= fit.ram_headroom.saturating_mul(9).div_ceil(10)
                    && request.last_host.as_deref() == Some(other.host.as_str())
            })
            .unwrap_or_else(|| &fits[0])
    });
    let ranking = best
        .into_iter()
        .map(|(host, _)| host.host.clone())
        .chain(
            fits.iter()
                .filter(|(host, _)| best.is_none_or(|(winner, _)| winner.host != host.host))
                .map(|(host, _)| host.host.clone()),
        )
        .collect();
    Ok(Choice {
        host: best.map(|(host, _)| host.host.clone()),
        reason: best.map_or_else(
            || "queue: no host admits".into(),
            |(_, fit)| fit.detail.clone(),
        ),
        free_mb: best.map(|(_, fit)| fit.free_mb),
        refusals,
        observations,
        inputs,
        cpu_closed_hosts,
        ranking,
    })
}
