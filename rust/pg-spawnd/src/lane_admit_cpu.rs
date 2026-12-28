//! Live CPU admission on the writer's destination, before any new claim or run record.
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
        let cpus = u64::from(pg_worker_core::fleet_slice::host_threads());
        limits
            .check(&proc, cpus, RunClass::Writer)
            .map_err(|error| pg_spawnd::lane_guard::Refusal {
                code: error.code(),
                message: error.to_string(),
            })?;
    }
    Ok(())
}
