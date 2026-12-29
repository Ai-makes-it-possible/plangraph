//! Live writer readings shared by the fleet publisher and the receiving spawner.
use super::{Demand, HostReading, Policy, Request, RunClass, StartCpuLimits};
use crate::{
    disk_runtime,
    host_probe::{self, HostProbe},
    host_profile::HostProfile,
    hosts::HostEntry,
    writer_start::Drives,
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LiveResources {
    pub(crate) ramp_mb: u64,
    pub(crate) load_limit: f64,
    pub(crate) pressure_limit: f64,
    pub(crate) cpu_avg60: Option<f64>,
    pub(crate) io: Option<f64>,
    windows_free_mb: Option<u64>,
    work: (PathBuf, u64),
    build: (PathBuf, u64),
}

/// An already measured start could not acquire enough room on the receiving host.
#[derive(Debug, thiserror::Error)]
pub enum Capacity {
    #[error("disk_capacity: {0}")]
    Disk(std::io::Error),
    #[error("host_capacity: {0}")]
    Host(String),
}

impl LiveResources {
    /// Apply the existing writer pressure rule and the chooser's workload load ceiling.
    pub(super) fn ceiling(&self, class: RunClass, ceiling: f64) -> Result<f64, String> {
        const IO_LIMIT: f64 = 40.0;
        if let Some(io) = self.io.filter(|io| *io >= IO_LIMIT) {
            return Err(format!("I/O pressure {io:.2}% >= {IO_LIMIT:.2}%"));
        }
        if class != RunClass::Writer && !class.builds() {
            return Ok(ceiling);
        }
        match self.cpu_avg60 {
            Some(pressure) if pressure >= self.pressure_limit => Err(format!(
                "CPU pressure avg60 {pressure:.2}% >= {:.2}%",
                self.pressure_limit
            )),
            Some(_) => Ok(ceiling),
            None => Ok(ceiling.min(self.load_limit)),
        }
    }

    /// Describe the selected paths and the effective free space read on them.
    pub(super) fn drives(&self) -> String {
        format!(
            "; work {} {} bytes; Cargo {} {} bytes",
            self.work.0.display(),
            self.work.1,
            self.build.0.display(),
            self.build.1
        )
    }

    /// Read limits and pressure from the receiver, with the already admitted disk measurements.
    pub fn measure(
        host: &HostEntry,
        checkout: &Path,
        proc: &Path,
        drives: &Drives,
        fallback: &Path,
    ) -> Result<Self, String> {
        let ramp_mb = RunClass::Writer
            .seed(&host.warmup, 1.0)
            .ok_or("missing writer demand")?
            .mem_mb;
        let StartCpuLimits {
            load_per_cpu,
            pressure_avg60,
        } = HostProfile::placement_cpu_limits(checkout, &host.id);
        let pressure = |resource, average| {
            host_probe::read_pressure(proc, resource, average).map_err(|e| e.to_string())
        };
        let windows_free_mb = (cfg!(target_os = "linux")
            && (host.wsl_distro.is_some() || std::env::var_os("WSL_DISTRO_NAME").is_some()))
        .then(|| crate::wsl_memory::read_powershell(|key| std::env::var_os(key), None))
        .transpose()?
        .map(|bytes| bytes >> 20);
        let build = drives
            .build
            .as_ref()
            .and_then(|b| Some((b.mount.clone()?, b.free_bytes?)))
            .ok_or("missing build drive reading")?;
        let work = if let Some((root, space)) = &drives.work {
            (root.clone(), space.free)
        } else {
            let free = disk_runtime::disk_space(fallback)
                .map_err(|e| e.to_string())?
                .free;
            if free < crate::work_disks::MIN_FREE_BYTES {
                return Err("fallback work directory below disk floor".into());
            }
            (fallback.into(), free)
        };
        Ok(Self {
            ramp_mb,
            load_limit: load_per_cpu,
            pressure_limit: pressure_avg60,
            cpu_avg60: pressure("cpu", "avg60")?,
            io: pressure("io", "avg10")?,
            windows_free_mb,
            work,
            build,
        })
    }

    /// Replace only resource values. Preserve gate, identity and freshness evidence.
    pub(crate) fn apply(self, row: &mut HostReading) {
        if let Some(windows) = self.windows_free_mb {
            row.mem_available_mb = row.mem_available_mb.map(|mb| mb.min(windows));
        }
        row.work_free_bytes = Some(self.work.1);
        row.cargo_free_bytes = Some(self.build.1);
        row.live = Some(self);
    }
}

/// Observe local swap activity over a bounded interval for an immediate start.
pub fn swap_rate(probe: &HostProbe, proc: &Path) -> Option<f64> {
    if probe.swap_total_mb == 0 || cfg!(windows) {
        return Some(0.0);
    }
    let began = Instant::now();
    std::thread::sleep(Duration::from_millis(100));
    let pages = host_probe::parse_swap_in(&std::fs::read_to_string(proc.join("vmstat")).ok()?)?;
    Some(pages.checked_sub(probe.swap_in_pages?)? as f64 / began.elapsed().as_secs_f64())
}

/// Load the receiver's profile through its registered product checkout.
pub fn profile(host: &HostEntry) -> Result<(PathBuf, Option<HostProfile>), String> {
    let repo = host
        .repo("plangraph")
        .ok_or("placement checkout unavailable")?;
    let checkout = PathBuf::from(crate::remote_steps::expand_home(&repo.root));
    let path = HostProfile::path_in(&checkout, &host.id);
    let profile = path
        .try_exists()
        .map_err(|e| e.to_string())?
        .then(|| HostProfile::load(&path))
        .transpose()?;
    if profile.as_ref().is_some_and(|p| p.host != host.id) {
        return Err("placement profile host mismatch".into());
    }
    Ok((checkout, profile))
}

/// Supply the exact receiver's resource inputs to the shared admission policy.
pub fn received(
    host: &HostEntry,
    probe: HostProbe,
    swap_rate: Option<f64>,
    resources: LiveResources,
) -> Result<HostReading, String> {
    if host.inventory_only() || host.writer_capacity() == 0 {
        return Err("writer placement closed at receiver".into());
    }
    let mut row = HostReading {
        host: host.id.clone(),
        controller: host.orchestration_only,
        ts: probe.ts_ms / 1000,
        mem_floor_mb: host.caps.mem_floor_mb,
        cpus: Some(probe.cpus),
        load1: probe.load1,
        mem_total_mb: Some(probe.mem_total_mb),
        mem_available_mb: Some(probe.mem_available_mb),
        psi_mem_avg10: probe.psi_mem_avg10,
        psi_cpu_avg10: probe.psi_cpu_avg10,
        swap_in_pages_per_s: swap_rate,
        ..HostReading::default()
    };
    resources.apply(&mut row);
    Ok(row)
}

/// Evaluate the receiving host after the native launcher has admitted the seat.
pub fn admit_received(row: HostReading) -> Result<String, Capacity> {
    let request = Request {
        now: row.ts,
        class: RunClass::Writer,
        demand: Demand {
            mem_mb: 1,
            cores: 1.0,
        },
        hosts: Vec::new(),
        reservations: Vec::new(),
        policy: Policy::default(),
        last_host: None,
        cpu_closed_hosts: Default::default(),
        completed_runs: Vec::new(),
        oom_runs: Vec::new(),
    };
    super::decide::fit(&row, &request, &mut Default::default())
        .map(|fit| fit.detail)
        .map_err(Capacity::Host)
}
