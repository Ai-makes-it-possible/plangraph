//! Host clock and cancellation sources for the preflight supervisor.
use pg_worker_core::test_process;
use std::io;

/// Arm interruption handling before a lease can be requested.
pub(super) fn install() -> io::Result<()> {
    test_process::install_signal_handlers()?;
    #[cfg(windows)]
    windows::install()?;
    Ok(())
}

/// Remember the Python caller so a terminated preflight stops its compiler.
pub(super) fn parent() -> u32 {
    #[cfg(unix)]
    // SAFETY: getppid has no preconditions.
    return unsafe { libc::getppid() } as u32;
    #[cfg(not(unix))]
    0
}

/// Observe signals and, on Unix, loss of the original caller.
pub(super) fn cancelled(owner: u32) -> bool {
    #[cfg(windows)]
    if windows::cancelled() {
        return true;
    }
    parent() != owner || test_process::interrupted()
}

/// Read the host-wide monotonic clock in nanoseconds.
pub(super) fn now() -> u64 {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime writes to the valid timespec.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0 {
            return (ts.tv_sec as u64) * 1_000_000_000 + ts.tv_nsec as u64;
        }
    }
    #[cfg(windows)]
    return windows::now();
    #[cfg(not(windows))]
    0
}

#[cfg(windows)]
mod windows {
    use std::{
        io,
        sync::atomic::{AtomicBool, Ordering},
    };

    static STOP: AtomicBool = AtomicBool::new(false);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
        fn QueryPerformanceFrequency(value: *mut i64) -> i32;
        fn QueryPerformanceCounter(value: *mut i64) -> i32;
    }

    /// Translate console interruption into the supervisor's cancellation signal.
    extern "system" fn interrupt(event: u32) -> i32 {
        if matches!(event, 0 | 1) {
            STOP.store(true, Ordering::Relaxed);
            1
        } else {
            0
        }
    }

    /// Register a handler for Ctrl+C and Ctrl+Break.
    pub(super) fn install() -> io::Result<()> {
        // SAFETY: interrupt is a process-lifetime handler with the Windows callback ABI.
        if unsafe { SetConsoleCtrlHandler(interrupt, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Observe the console cancellation flag.
    pub(super) fn cancelled() -> bool {
        STOP.load(Ordering::Relaxed)
    }

    /// Read the Windows host monotonic clock without wall-clock conversions.
    pub(super) fn now() -> u64 {
        let (mut ticks, mut frequency) = (0, 0);
        // SAFETY: both calls write one i64 to a live destination.
        if unsafe {
            QueryPerformanceCounter(&mut ticks) == 0
                || QueryPerformanceFrequency(&mut frequency) == 0
        } || frequency <= 0
            || ticks < 0
        {
            return 0;
        }
        (ticks as u128 * 1_000_000_000 / frequency as u128) as u64
    }
}
