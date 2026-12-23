//! Unix PID evidence used by supervisor and external-run reconciliation.
use std::io;

/// Prove that a positive PID exited or, on Linux, belongs to a different process.
pub fn pid_gone(pid: u32, expected_start: Option<u64>) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => {
            return pg_worker_core::run::group_unix::parse_stat(&stat).is_some_and(
                |(state, _, start)| {
                    matches!(state, 'Z' | 'X')
                        || expected_start.is_some_and(|expected| start != expected)
                },
            );
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return false,
    }
    #[cfg(not(target_os = "linux"))]
    let _ = expected_start;
    // SAFETY: signal zero only probes existence of this positive PID.
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}
