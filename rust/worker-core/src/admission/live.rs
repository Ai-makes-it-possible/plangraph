//! Resource observations from registered seat targets, for the shared chooser.
use super::{decide, Choice, Demand, HostReading, Policy, Request, RunClass};
use crate::{
    host_probe::{self, HostProbe},
    host_profile::{DriveRole, HostProfile},
    hosts::{HostEntry, HostRegistry, Role, Transport},
    work_disks::{Volume, VolumeSet},
    writer_start::{Drives, Unbuilt},
};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    time::{Duration, Instant},
};

#[derive(Debug, Deserialize, Serialize)]
pub struct Sample {
    probe: HostProbe,
    psi_io_avg10: Option<f64>,
    swap_in_pages_per_s: Option<f64>,
    cpu_limit: f64,
    windows_free_mb: Option<u64>,
    work: Option<VolumeSet>,
    build: Option<VolumeSet>,
}

#[derive(Clone, Debug)]
pub(crate) struct LiveResources {
    pub ramp_mb: u64,
    pub cpu_limit: f64,
    pub io: Option<f64>,
    pub work: Option<Volume>,
    pub build: Option<Volume>,
}

impl LiveResources {
    /// Apply measured I/O pressure and the host CPU limit before projecting the next seat.
    pub(super) fn ceiling(&self, limit: f64) -> Result<f64, String> {
        use super::reading::nonnegative;
        const MAX_IO_PRESSURE: f64 = 40.0;
        let io = nonnegative(Some(self.io.unwrap_or_default()), "I/O pressure")?;
        if io >= MAX_IO_PRESSURE {
            return Err(format!("I/O pressure {io:.2}% >= {MAX_IO_PRESSURE:.2}%"));
        }
        Ok(limit.min(nonnegative(Some(self.cpu_limit), "host CPU load limit")?))
    }

    /// Name the selected work and build filesystems and the floors used for them.
    pub(super) fn drives(&self) -> String {
        [("work", self.work.as_ref()), ("build", self.build.as_ref())]
            .into_iter()
            .filter_map(|(role, volume)| {
                volume.map(|v| format!("; {role} {} floor {} bytes", v.path.display(), v.floor))
            })
            .collect()
    }
}

impl Sample {
    /// Judge only the exact mounts the target picked. The checkout fallback is a real path.
    pub fn for_reservation(mut self, drives: &Drives, fallback: Option<&Path>) -> Self {
        if let Some(path) = fallback {
            self.work = Some(VolumeSet::checkout(path.to_owned()));
        } else if let Some(work) = &mut self.work {
            work.bind(drives.work.as_ref().map(|(path, _)| path.as_path()), true);
        }
        if let Some(build) = &mut self.build {
            build.bind(
                drives.build.as_ref().and_then(|p| p.mount.as_deref()),
                false,
            );
        }
        self
    }

    /// Read local resource counters and both configured drive roles.
    pub fn measure(
        host: &HostEntry,
        checkout: &Path,
        profile: Option<&HostProfile>,
        others: &[Unbuilt],
    ) -> Result<Self, String> {
        let proc = Path::new("/proc");
        let error = |e: std::io::Error| e.to_string();
        let began = Instant::now();
        let probe = host_probe::probe_load_optional(&host.id, proc).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let probe = HostProbe {
            load1: windows_cpu().map(|busy| busy * probe.cpus as f64),
            ..probe
        };
        let state = crate::cleanup_policy::site_state()
            .unwrap_or_else(|_| crate::remote_steps::expand_home(&host.state_dir).into());
        let home = std::env::home_dir().ok_or("placement home unavailable")?;
        let drives = |role| {
            profile
                .filter(|profile| !profile.drives_for(role).is_empty())
                .map(|profile| {
                    VolumeSet::measure(
                        profile,
                        home.to_str().unwrap_or_default(),
                        role,
                        others,
                        &state,
                    )
                })
                .transpose()
                .map_err(error)
        };
        let work =
            drives(DriveRole::Worktree)?.or_else(|| Some(VolumeSet::checkout(checkout.into())));
        let build = drives(DriveRole::Build)?;
        let swap_in_pages_per_s = if probe.swap_total_mb == 0 || cfg!(windows) {
            Some(0.0)
        } else {
            std::thread::sleep(Duration::from_millis(100).saturating_sub(began.elapsed()));
            std::fs::read_to_string(proc.join("vmstat"))
                .ok()
                .and_then(|text| host_probe::parse_swap_in(&text))
                .and_then(|pages| pages.checked_sub(probe.swap_in_pages?))
                .map(|pages| pages as f64 / began.elapsed().as_secs_f64())
        };
        Ok(Self {
            probe,
            work,
            build,
            swap_in_pages_per_s,
            cpu_limit: HostProfile::placement_cpu_threshold(checkout, &host.id, None),
            psi_io_avg10: host_probe::read_pressure(proc, "io", "avg10").map_err(error)?,
            windows_free_mb: (host.wsl_distro.is_some()
                || std::env::var_os("WSL_DISTRO_NAME").is_some())
            .then(windows_free_mb)
            .transpose()?,
        })
    }
}

/// Read physical memory available to Windows when running in a WSL guest.
fn windows_free_mb() -> Result<u64, String> {
    let bytes = crate::host_command::output(
        std::process::Command::new("powershell.exe").args([
            "-NoProfile",
            "-Command",
            "(Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory",
        ]),
        Duration::from_secs(1),
    )
    .map_err(|_| "Windows placement counter unavailable")?;
    String::from_utf8_lossy(&bytes)
        .replace('\0', "")
        .trim()
        .parse::<u64>()
        .map(|kb| kb / 1024)
        .map_err(|_| "invalid Windows placement counter".into())
}

/// Sample native Windows busy time. Kernel time includes idle time.
#[cfg(windows)]
fn windows_cpu() -> Option<f64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
    let read = || {
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        // SAFETY: Each argument is a distinct writable FILETIME.
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        (ok != 0).then(|| {
            [idle, kernel, user]
                .map(|t| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime))
        })
    };
    let [idle, kernel, user] = read()?;
    std::thread::sleep(Duration::from_millis(100));
    let [next_idle, next_kernel, next_user] = read()?;
    let total = next_kernel.checked_sub(kernel)? + next_user.checked_sub(user)?;
    let busy = total.checked_sub(next_idle.checked_sub(idle)?)?;
    (total != 0).then(|| busy as f64 / total as f64)
}

/// Probe the admitted registry candidates concurrently and pass them to the shared chooser.
pub fn choose(
    registry: &HostRegistry,
    class: RunClass,
    target: bool,
    probe: impl Fn(&HostEntry, bool) -> Result<Sample, String> + Sync,
) -> Result<(Request, Choice), String> {
    let role = match class {
        RunClass::Writer => Role::Implement,
        RunClass::Reviewer | RunClass::ReviewerBuild => Role::Review,
        RunClass::Research => Role::Research,
        _ => return Err("unsupported live seat class".into()),
    };
    let local = &registry.self_host().id;
    let samples = std::thread::scope(|scope| {
        let probe = &probe;
        let mut pending = Vec::new();
        for host in &registry.hosts {
            let here = &host.id == local;
            let remote = !target && host.remote_placement && host.transport == Transport::Ssh;
            if host.inventory_only()
                || !host.roles.contains(&role)
                || (!here && !remote)
                || host.caps.max_runs == 0
                || class == RunClass::Writer && host.writer_capacity() == 0
            {
                continue;
            }
            if let Some(ramp) = class.seed(&host.warmup, 1.0) {
                pending.push((host, ramp, scope.spawn(move || probe(host, here))));
            }
        }
        pending
            .into_iter()
            .map(|(host, ramp, task)| {
                let reply = task.join().map_err(|_| "placement probe failed".to_owned());
                (host, ramp, reply.and_then(|sample| sample))
            })
            .collect::<Vec<_>>()
    });
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let request = Request {
        now: now / 1000,
        class,
        demand: Demand {
            mem_mb: 1,
            cores: 1.0,
        },
        hosts: samples
            .into_iter()
            .map(|(host, ramp, sample)| reading(host, ramp, now, sample, class))
            .collect(),
        reservations: Vec::new(),
        policy: Policy::default(),
        last_host: None,
        cpu_closed_hosts: Default::default(),
        completed_runs: Vec::new(),
        oom_runs: Vec::new(),
    };
    let choice = decide(&request)?;
    Ok((request, choice))
}

/// Bind the sample to its host and timestamp before translating its measured values.
fn reading(
    host: &HostEntry,
    ramp: Demand,
    now: u64,
    sample: Result<Sample, String>,
    class: RunClass,
) -> HostReading {
    let mut base = HostReading {
        host: host.id.clone(),
        host_class: host.class,
        controller: host.orchestration_only,
        placement_fallback: host.placement_fallback,
        placement_open: true,
        mem_floor_mb: host.caps.mem_floor_mb,
        ..HostReading::default()
    };
    let sample = sample.and_then(|sample| {
        if sample.probe.host_id != host.id {
            return Err("placement probe host mismatch".into());
        }
        if sample.probe.ts_ms > now {
            return Err("unknown: future placement reading".into());
        }
        super::reading_age(now / 1000, sample.probe.ts_ms / 1000)?;
        Ok(sample)
    });
    let sample = match sample {
        Ok(sample) => sample,
        Err(reason) => {
            base.readiness_refusal = Some(reason);
            return base;
        }
    };
    let work = sample.work.as_ref().and_then(|v| v.select(false));
    let build = sample.build.as_ref().and_then(|v| v.select(true));
    let missing = match (work, build) {
        (None, _) => Some(("work", &sample.work)),
        (_, None) if class.builds() || class == RunClass::Writer => Some(("build", &sample.build)),
        _ => None,
    };
    let readiness_refusal =
        missing.map(|(role, volumes)| format!("disk_low: no eligible {role} disk ({volumes:?})"));
    let p = sample.probe;
    HostReading {
        readiness_refusal,
        ts: p.ts_ms / 1000,
        reachable: true,
        mem_total_mb: Some(p.mem_total_mb),
        mem_available_mb: match sample.windows_free_mb {
            Some(windows) => Some(windows.min(p.mem_available_mb)),
            None if host.wsl_distro.is_some() => None,
            None => Some(p.mem_available_mb),
        },
        cpus: Some(p.cpus),
        load1: p.load1,
        psi_cpu_avg10: p.psi_cpu_avg10,
        psi_mem_avg10: p.psi_mem_avg10,
        swap_total_mb: Some(p.swap_total_mb),
        swap_used_mb: p.swap_total_mb.checked_sub(p.swap_free_mb),
        swap_in_pages_per_s: sample.swap_in_pages_per_s,
        work_free_bytes: work.and_then(|v| v.free(false)),
        cargo_free_bytes: build.and_then(|v| v.free(true)),
        live: Some(LiveResources {
            ramp_mb: ramp.mem_mb,
            cpu_limit: sample.cpu_limit,
            io: sample.psi_io_avg10,
            work: work.cloned(),
            build: build.cloned(),
        }),
        ..base
    }
}
