use super::RunClass;
use crate::host_probe::{self, CpuHeadroom, DEFAULT_CPU_LOAD_THRESHOLD};
use std::{io, path::Path};

/// Stable admission refusal codes for pressure and load.
pub const CPU_SHORT: &str = "cpu_short";
pub const CPU_LOAD: &str = "cpu_load";

/// CPU limits for admission on the computer that will start the run.
#[derive(Clone, Copy, Debug)]
pub struct StartCpuLimits {
    pub load_per_cpu: f64,
    pub pressure_avg60: f64,
}

impl Default for StartCpuLimits {
    fn default() -> Self {
        Self {
            load_per_cpu: DEFAULT_CPU_LOAD_THRESHOLD,
            pressure_avg60: 20.0,
        }
    }
}

/// The local measurement that prevented a new start.
#[derive(Debug, thiserror::Error)]
pub enum StartCpuRefusal {
    #[error("{CPU_SHORT}: some avg60 {value:.2} >= {limit:.2} percent")]
    Pressure { value: f64, limit: f64 },
    #[error("{CPU_SHORT}: {0} (some avg60 limit {1:.2} percent)")]
    PressureUnavailable(io::Error, f64),
    #[error("{CPU_LOAD}: load {value:.2} per cpu >= {limit:.2}")]
    Load { value: f64, limit: f64 },
    #[error("{CPU_LOAD}: load unknown: {0}")]
    LoadUnavailable(String),
}

impl StartCpuRefusal {
    /// The refusal code used by callers of the target's admission boundary.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Pressure { .. } | Self::PressureUnavailable(..) => CPU_SHORT,
            Self::Load { .. } | Self::LoadUnavailable(_) => CPU_LOAD,
        }
    }
}

impl StartCpuLimits {
    /// Judge a fresh local sample. Only writers and build classes require CPU PSI when supported.
    pub fn check(self, proc: &Path, cpus: u64, class: RunClass) -> Result<(), StartCpuRefusal> {
        if class == RunClass::Writer || class.builds() {
            let pressure = host_probe::read_pressure(proc, "cpu", "avg60").map_err(|error| {
                StartCpuRefusal::PressureUnavailable(error, self.pressure_avg60)
            })?;
            if let Some(value) = pressure.filter(|value| *value >= self.pressure_avg60) {
                return Err(StartCpuRefusal::Pressure {
                    value,
                    limit: self.pressure_avg60,
                });
            }
        }
        let (load, _, _) = host_probe::read_loadavg(proc).map_err(|error| {
            let detail = match error {
                host_probe::HostProbeError::Io(error) => format!("loadavg unreadable: {error}"),
                error => error.to_string(),
            };
            StartCpuRefusal::LoadUnavailable(detail)
        })?;
        let cpu = CpuHeadroom::new(Some(load), cpus, None)
            .ok_or_else(|| StartCpuRefusal::LoadUnavailable("no available CPUs".into()))?;
        if cpu.load_per_core >= self.load_per_cpu {
            return Err(StartCpuRefusal::Load {
                value: cpu.load_per_core,
                limit: self.load_per_cpu,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "start_cpu_tests.rs"]
mod tests;
