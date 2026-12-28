//! Live CPU admission at the destination's native writer start.
use pg_worker_core::admission::{writer_capacity_reason, StartCpuRefusal, CPU_LOAD, CPU_SHORT};

pub(crate) const EXIT_CODE: i32 = 3;
pub(crate) const BATCH_EXIT_CODE: i32 = 2;

/// Recover the stable CPU code from a refusal carried through a text boundary.
pub(crate) fn reason(message: &str) -> Option<&'static str> {
    writer_capacity_reason(message).filter(|code| matches!(*code, CPU_SHORT | CPU_LOAD))
}

/// Read the destination once, using its configured limits if the host is registered.
pub(crate) fn check() -> Result<(), StartCpuRefusal> {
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
        limits.check(&proc, cpus, RunClass::Writer)?;
    }
    Ok(())
}
