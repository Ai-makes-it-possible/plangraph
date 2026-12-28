use super::{valid_host, HostProfile};
use crate::{admission::StartCpuLimits, host_probe::DEFAULT_CPU_LOAD_THRESHOLD};
use std::path::Path;

impl HostProfile {
    /// Read the CPU cutoff from the host profile, falling back to its older placement setting.
    pub fn placement_cpu_threshold(checkout: &Path, host: &str, legacy: Option<f64>) -> f64 {
        let profile = placement_profile(checkout, host);
        load_limit(profile.as_ref(), legacy)
    }

    /// Resolve both local start limits from the same trusted host profile.
    pub fn placement_cpu_limits(checkout: &Path, host: &str) -> StartCpuLimits {
        let profile = placement_profile(checkout, host);
        let defaults = StartCpuLimits::default();
        StartCpuLimits {
            load_per_cpu: load_limit(profile.as_ref(), None),
            pressure_avg60: profile
                .and_then(|profile| profile.cpu_pressure_avg60_threshold)
                .filter(|limit| *limit > 0.0 && *limit <= 100.0)
                .unwrap_or(defaults.pressure_avg60),
        }
    }
}

/// Only a registry ID can select a profile below the trusted checkout.
fn placement_profile(checkout: &Path, host: &str) -> Option<HostProfile> {
    valid_host(host)
        .then(|| HostProfile::load(&HostProfile::path_in(checkout, host)).ok())
        .flatten()
}

/// Keep the precedence and validity checks used by the existing load rule.
fn load_limit(profile: Option<&HostProfile>, legacy: Option<f64>) -> f64 {
    [
        profile.and_then(|profile| profile.cpu_load_threshold),
        legacy,
    ]
    .into_iter()
    .flatten()
    .find(|limit| limit.is_finite() && *limit > 0.0)
    .unwrap_or(DEFAULT_CPU_LOAD_THRESHOLD)
}
