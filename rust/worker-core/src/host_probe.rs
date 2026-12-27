//! Host capacity only; attempt outcomes live in `probe`.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

mod placement;

/// Disk measurements to include alongside the live host counters.
#[derive(Clone, Copy)]
pub enum ProbeVolumes<'a> {
    Configured,
    Checkout(&'a std::path::Path),
    SeatWorkRoot,
    ResourcesOnly,
}

/// Default one-minute load per CPU above which a host yields new build jobs.
pub const DEFAULT_CPU_LOAD_THRESHOLD: f64 = 0.8;

/// CPU indicators from one host sample, normalized for comparisons across machines.
#[derive(Clone, Copy, Debug)]
pub struct CpuHeadroom {
    pub load_per_core: f64,
    pub psi_avg10: Option<f64>,
}

impl CpuHeadroom {
    /// Normalize load by available processors and keep a valid CPU pressure reading.
    pub fn new(load1: Option<f64>, cpus: u64, psi_avg10: Option<f64>) -> Option<Self> {
        let load = load1.filter(|load| load.is_finite() && *load >= 0.0)?;
        (cpus > 0).then(|| Self {
            load_per_core: load / cpus as f64,
            psi_avg10: psi_avg10.filter(|value| (0.0..=100.0).contains(value)),
        })
    }

    /// Prefer hosts with less load or fewer stalled tasks. Equal readings retain input order.
    pub fn compare(self, other: Self) -> Ordering {
        let pressure = |reading: Self| reading.psi_avg10.unwrap_or(0.0) / 100.0;
        self.load_per_core
            .max(pressure(self))
            .total_cmp(&other.load_per_core.max(pressure(other)))
            .then_with(|| self.load_per_core.total_cmp(&other.load_per_core))
            .then_with(|| pressure(self).total_cmp(&pressure(other)))
    }

    /// Explain the placement using the actual sampled CPU indicators and free RAM.
    pub fn reason(self, free_mb: u64) -> String {
        let psi = self
            .psi_avg10
            .map_or_else(|| "unknown".into(), |value| format!("{value:.2}"));
        format!(
            "cpu_headroom load_per_core={:.2} psi_avg10={psi} free_mb={free_mb}",
            self.load_per_core
        )
    }
}

/// Host capacity snapshot. On Windows, swap is an estimate: total is commit
/// limit minus physical RAM (ullTotalPageFile - ullTotalPhys), not actual
/// pagefile size. Free swap similarly subtracts available RAM from available
/// commit; both subtractions saturate at zero.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HostProbe {
    pub host_id: String,
    pub os: String,
    pub mem_total_mb: u64,
    pub mem_available_mb: u64,
    pub swap_total_mb: u64,
    pub swap_free_mb: u64,
    pub cpus: usize,
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub load15: Option<f64>,
    pub psi_mem_avg10: Option<f64>,
    pub psi_cpu_avg10: Option<f64>,
    pub swap_in_pages: Option<u64>,
    #[serde(default)]
    pub swap_in_pages_per_s: Option<f64>,
    #[serde(default)]
    pub psi_io_avg10: Option<f64>,
    #[serde(default)]
    pub pressure_error: Option<String>,
    #[serde(default)]
    pub work_free_bytes: Option<u64>,
    #[serde(default)]
    pub cargo_free_bytes: Option<u64>,
    #[serde(default)]
    pub cargo_tools_ok: Option<bool>,
    #[serde(default)]
    pub work_drive: Option<String>,
    #[serde(default)]
    pub cargo_drive: Option<String>,
    #[serde(default)]
    pub work_floor_bytes: Option<u64>,
    /// A measured selection failure under the destination's work-root policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_disk_refusal: Option<String>,
    #[serde(default)]
    pub writers_running: Option<u64>,
    #[serde(default)]
    pub writer_places: Option<u64>,
    #[serde(default)]
    pub windows_free_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<crate::admission::release::ReleaseEvidence>,
    pub ts_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct MemInfo {
    pub mem_total_mb: u64,
    pub mem_available_mb: u64,
    pub swap_total_mb: u64,
    pub swap_free_mb: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum HostProbeError {
    #[error("missing or invalid {0}")]
    Invalid(&'static str),
    #[error("host capacity I/O failed")]
    Io(#[from] std::io::Error),
    #[error("system clock is outside the supported range")]
    Clock,
    #[error("unsupported operating system")]
    Unsupported,
}

/// Parse required Linux kB counters, rounding down to MiB. Never infer availability.
pub fn parse_meminfo(text: &str) -> Result<MemInfo, HostProbeError> {
    let counter = |key: &'static str| -> Result<u64, HostProbeError> {
        let value = text
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .ok_or(HostProbeError::Invalid(key))?;
        let mut fields = value.split_whitespace();
        let kb = fields
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(HostProbeError::Invalid(key))?;
        if fields.next() != Some("kB") || fields.next().is_some() {
            return Err(HostProbeError::Invalid(key));
        }
        Ok(kb / 1024)
    };
    Ok(MemInfo {
        mem_total_mb: counter("MemTotal:")?,
        mem_available_mb: counter("MemAvailable:")?,
        swap_total_mb: counter("SwapTotal:")?,
        swap_free_mb: counter("SwapFree:")?,
    })
}

pub fn parse_loadavg(text: &str) -> Result<(f64, f64, f64), HostProbeError> {
    let mut fields = text.split_whitespace();
    let mut next = || {
        fields
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or(HostProbeError::Invalid("loadavg"))
    };
    Ok((next()?, next()?, next()?))
}

/// Parse the percentage of time at least one task was stalled over the given PSI window.
pub fn parse_pressure(text: &str, window: &str) -> Option<f64> {
    text.lines()
        .find_map(|line| line.strip_prefix("some "))?
        .split_whitespace()
        .filter_map(|field| field.split_once('='))
        .find_map(|(key, value)| (key == window).then_some(value))?
        .parse()
        .ok()
        .filter(|pressure| (0.0..=100.0).contains(pressure))
}

pub(crate) fn parse_swap_in(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| {
            let (key, value) = line.split_once(char::is_whitespace)?;
            (key == "pswpin").then_some(value.trim())
        })?
        .parse()
        .ok()
}

#[cfg(target_os = "linux")]
fn capacity() -> Result<(MemInfo, [Option<f64>; 3]), HostProbeError> {
    capacity_at(std::path::Path::new("/proc"), true)
}

/// Linux counters under `proc_root`. Memory is required; the load average is required only
/// when `load_required`, otherwise an unreadable or malformed `loadavg` reads as no load.
#[cfg(target_os = "linux")]
fn capacity_at(
    proc_root: &std::path::Path,
    load_required: bool,
) -> Result<(MemInfo, [Option<f64>; 3]), HostProbeError> {
    let mem = parse_meminfo(&std::fs::read_to_string(proc_root.join("meminfo"))?)?;
    let load = std::fs::read_to_string(proc_root.join("loadavg"))
        .map_err(HostProbeError::from)
        .and_then(|text| parse_loadavg(&text));
    match load {
        Ok((a, b, c)) => Ok((mem, [Some(a), Some(b), Some(c)])),
        Err(error) if load_required => Err(error),
        Err(_) => Ok((mem, [None; 3])),
    }
}

#[cfg(windows)]
fn capacity() -> Result<(MemInfo, [Option<f64>; 3]), HostProbeError> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: MEMORYSTATUSEX is a plain C data structure; zero is valid for its fields.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: status is initialized, sized, and writable for the duration of the call.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // Windows pagefile counters describe commit limits, so swap below is only
    // an estimate, not a measurement of pagefile size (including disabled files).
    let mb = 1024 * 1024;
    Ok((
        MemInfo {
            mem_total_mb: status.ullTotalPhys / mb,
            mem_available_mb: status.ullAvailPhys / mb,
            swap_total_mb: status.ullTotalPageFile.saturating_sub(status.ullTotalPhys) / mb,
            swap_free_mb: status.ullAvailPageFile.saturating_sub(status.ullAvailPhys) / mb,
        },
        [None; 3],
    ))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn capacity() -> Result<(MemInfo, [Option<f64>; 3]), HostProbeError> {
    Err(HostProbeError::Unsupported)
}

pub fn probe(host_id: &str) -> Result<HostProbe, HostProbeError> {
    probe_load_optional_at_with(host_id, std::path::Path::new("/proc"), capacity()?)
}

/// Like `probe`, but reads `proc_root` instead of `/proc` and reports `load1: None` when the
/// load average cannot be read, so a caller that only paces on load still gets valid memory.
/// Where there is no Linux `/proc` this is `probe`.
pub fn probe_load_optional(
    host_id: &str,
    proc_root: &std::path::Path,
) -> Result<HostProbe, HostProbeError> {
    probe_load_optional_at_with(host_id, proc_root, optional_capacity(proc_root)?)
}

/// Like `probe_load_optional`, with CPU count and timestamp supplied by the caller.
pub fn probe_load_optional_at(
    host_id: &str,
    proc_root: &std::path::Path,
    cpus: usize,
    ts_ms: u64,
) -> Result<HostProbe, HostProbeError> {
    let mut reading = with_capacity(host_id, optional_capacity(proc_root)?, cpus, ts_ms);
    add_pressure_and_swap(&mut reading, proc_root);
    Ok(reading)
}

fn optional_capacity(
    proc_root: &std::path::Path,
) -> Result<(MemInfo, [Option<f64>; 3]), HostProbeError> {
    #[cfg(target_os = "linux")]
    return capacity_at(proc_root, false);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = proc_root;
        capacity()
    }
}

fn probe_load_optional_at_with(
    host_id: &str,
    proc_root: &std::path::Path,
    capacity: (MemInfo, [Option<f64>; 3]),
) -> Result<HostProbe, HostProbeError> {
    let cpus = std::thread::available_parallelism()?.get();
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| HostProbeError::Clock)?
        .as_millis()
        .try_into()
        .map_err(|_| HostProbeError::Clock)?;
    let mut reading = with_capacity(host_id, capacity, cpus, ts_ms);
    add_pressure_and_swap(&mut reading, proc_root);
    Ok(reading)
}

fn add_pressure_and_swap(reading: &mut HostProbe, proc_root: &std::path::Path) {
    if cfg!(target_os = "linux") {
        let read = |name| std::fs::read_to_string(proc_root.join(name)).ok();
        reading.psi_mem_avg10 =
            read("pressure/memory").and_then(|text| parse_pressure(&text, "avg10"));
        let mut pressure = |name, label| match std::fs::read_to_string(proc_root.join(name)) {
            Ok(text) => parse_pressure(&text, "avg10").or_else(|| {
                reading.pressure_error = Some(format!("unknown: malformed {label} pressure"));
                None
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => {
                reading.pressure_error = Some(format!("unknown: unreadable {label} pressure"));
                None
            }
        };
        reading.psi_cpu_avg10 = pressure("pressure/cpu", "CPU");
        reading.psi_io_avg10 = pressure("pressure/io", "I/O");
        reading.swap_in_pages = read("vmstat").and_then(|text| parse_swap_in(&text));
    }
}

fn with_capacity(
    host_id: &str,
    (mem, [load1, load5, load15]): (MemInfo, [Option<f64>; 3]),
    cpus: usize,
    ts_ms: u64,
) -> HostProbe {
    HostProbe {
        host_id: host_id.to_owned(),
        os: std::env::consts::OS.to_owned(),
        mem_total_mb: mem.mem_total_mb,
        mem_available_mb: mem.mem_available_mb,
        swap_total_mb: mem.swap_total_mb,
        swap_free_mb: mem.swap_free_mb,
        cpus,
        load1,
        load5,
        load15,
        psi_mem_avg10: None,
        psi_cpu_avg10: None,
        swap_in_pages: None,
        swap_in_pages_per_s: None,
        psi_io_avg10: None,
        pressure_error: None,
        work_free_bytes: None,
        cargo_free_bytes: None,
        cargo_tools_ok: None,
        work_drive: None,
        cargo_drive: None,
        work_floor_bytes: None,
        work_disk_refusal: None,
        writers_running: None,
        writer_places: None,
        windows_free_mb: None,
        release: None,
        ts_ms,
    }
}

/// Derive swap-in pressure from distinct, adjacent counter observations of one host.
pub(crate) fn swap_in_rate(prior: &HostProbe, probe: &HostProbe) -> Option<f64> {
    let elapsed = probe.ts_ms.checked_sub(prior.ts_ms)?;
    if elapsed == 0 || elapsed > crate::host_readiness::MAX_AGE_SECS * 1000 {
        return None;
    }
    let pages = probe.swap_in_pages?.checked_sub(prior.swap_in_pages?)?;
    Some(pages as f64 * 1000.0 / elapsed as f64)
}

#[cfg(test)]
mod tests;
