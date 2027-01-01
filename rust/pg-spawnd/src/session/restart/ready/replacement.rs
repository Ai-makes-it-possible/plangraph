//! A replacement must be linked to the current row and predate the ready marker.

use super::ReadyProcess;
use serde_json::Value;
#[cfg(target_os = "linux")]
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn qualifies(process: &ReadyProcess, row: &Value, ready_at: f64) -> bool {
    let ReadyProcess::Verified { pid, start } = process else {
        return false;
    };
    row["pid"].as_i64() == Some(*pid)
        && row["procStart"]
            .as_str()
            .is_none_or(|recorded| recorded == start)
        && start
            .parse::<u64>()
            .ok()
            .zip(boot_time())
            .is_some_and(|(start, (boot, ticks))| boot + (start as f64 + 1.0) / ticks < ready_at)
}

#[cfg(target_os = "linux")]
fn boot_time() -> Option<(f64, f64)> {
    let mut elapsed = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the kernel writes the elapsed time through a valid pointer.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut elapsed) } != 0 {
        return None;
    }
    // SAFETY: sysconf reads the tick frequency and does not take a pointer.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    let uptime = elapsed.tv_sec as f64 + elapsed.tv_nsec as f64 / 1_000_000_000.0;
    (ticks > 0).then_some((now - uptime, ticks as f64))
}

#[cfg(not(target_os = "linux"))]
fn boot_time() -> Option<(f64, f64)> {
    None
}
