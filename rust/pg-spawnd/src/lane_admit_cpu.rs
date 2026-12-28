//! Live CPU admission on the writer's destination, before any new claim or run record.
use pg_worker_core::admission::{CPU_LOAD, CPU_SHORT};
use std::time::{Duration, Instant};

/// Leave time for an ordinary lane check within the compatibility adapter's 60-second call.
pub(super) const ORDINARY_WAIT_LIMIT: Duration = Duration::from_secs(45);

/// Native lane admission already requires the implement role, including for batch cards.
pub(super) fn check_writer() -> Result<(), pg_spawnd::lane_guard::Refusal> {
    #[cfg(target_os = "linux")]
    {
        use pg_worker_core::{admission::RunClass, host_profile::HostProfile, remote_steps};
        use std::path::{Path, PathBuf};

        let limits = crate::worker_liveness::registry()
            .ok()
            .and_then(|registry| {
                let local = registry.self_host();
                let checkout = remote_steps::expand_home(&local.repo("plangraph")?.root);
                Some(HostProfile::placement_cpu_limits(
                    Path::new(&checkout),
                    &local.id,
                ))
            })
            .unwrap_or_default();
        let proc = std::env::var_os("PLANGRAPH_PROC_ROOT")
            .map_or_else(|| PathBuf::from("/proc"), PathBuf::from);
        let cpus = std::thread::available_parallelism().map_or(0, |count| count.get() as u64);
        limits
            .check(&proc, cpus, RunClass::Writer)
            .map_err(|error| pg_spawnd::lane_guard::Refusal {
                code: error.code(),
                message: error.to_string(),
            })?;
    }
    Ok(())
}

/// Retry temporary CPU refusals inside the caller's existing admission window and poll cadence.
/// Each attempt returns before waiting, releasing the batch lock and any other attempt state.
pub(super) fn retry_before<T>(
    deadline: Instant,
    mut attempt: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    let now = Instant::now();
    let maximum = deadline.saturating_duration_since(now);
    let wait = seconds("PLANGRAPH_ADMISSION_WAIT_S", 120.0).min(maximum.as_secs_f64());
    let deadline = now + Duration::from_secs_f64(wait);
    let interval =
        Duration::from_secs_f64(seconds("PLANGRAPH_ADMISSION_POLL_S", 15.0).clamp(0.01, 60.0));
    loop {
        let result = attempt();
        if !result
            .as_ref()
            .is_err_and(|error| matches!(super::refusal_reason(error), Some(CPU_SHORT | CPU_LOAD)))
            || deadline.saturating_duration_since(Instant::now()) <= interval
        {
            return result;
        }
        std::thread::sleep(interval);
        if Instant::now() >= deadline {
            return result;
        }
    }
}

/// Read the nonnegative seconds shared with the placement queue.
fn seconds(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(default)
}
