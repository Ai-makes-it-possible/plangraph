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

/// Watch the original caller across launcher indirection and compiler admission.
pub(super) struct Owner {
    #[cfg(unix)]
    pid: libc::pid_t,
    #[cfg(target_os = "linux")]
    start: Option<u64>,
    #[cfg(windows)]
    process: std::os::windows::io::OwnedHandle,
}

impl Owner {
    pub(super) fn watch(pid: u32) -> io::Result<Self> {
        if pid == 0 || pid > i32::MAX as u32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid preflight caller pid",
            ));
        }
        #[cfg(unix)]
        {
            Ok(Self {
                pid: pid as libc::pid_t,
                #[cfg(target_os = "linux")]
                start: linux_start(pid),
            })
        }
        #[cfg(windows)]
        {
            windows::open_owner(pid).map(|process| Self { process })
        }
    }

    pub(super) fn cancelled(&self) -> bool {
        test_process::interrupted() || self.exited()
    }

    #[cfg(target_os = "linux")]
    fn exited(&self) -> bool {
        self.start.is_none() || self.start != linux_start(self.pid as u32)
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn exited(&self) -> bool {
        // SAFETY: a positive pid and signal zero only test process existence.
        let missing = unsafe { libc::kill(self.pid, 0) < 0 };
        missing && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }

    #[cfg(windows)]
    fn exited(&self) -> bool {
        windows::exited(&self.process)
    }
}

#[cfg(target_os = "linux")]
fn linux_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (state, _, start) = pg_worker_core::run::group_unix::parse_stat(&stat)?;
    (!matches!(state, 'Z' | 'X')).then_some(start)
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
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        sync::atomic::{AtomicBool, Ordering},
    };
    use windows_sys::Win32::{
        Foundation::WAIT_TIMEOUT,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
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

    /// Keep a handle to this process instance even if Windows reuses its pid.
    pub(super) fn open_owner(pid: u32) -> io::Result<OwnedHandle> {
        // SAFETY: a process ID is a value, and this rights mask only grants waiting.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcess returned a new handle for this caller to close.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    pub(super) fn exited(process: &OwnedHandle) -> bool {
        // SAFETY: the owned process handle stays valid throughout the zero-duration wait.
        let state = unsafe { WaitForSingleObject(process.as_raw_handle(), 0) };
        STOP.load(Ordering::Relaxed) || state != WAIT_TIMEOUT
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn owner_watch_cancels_after_the_same_process_exits() {
        #[cfg(unix)]
        let mut command = Command::new("sleep");
        #[cfg(unix)]
        command.arg("10");
        #[cfg(windows)]
        let mut command = Command::new("powershell.exe");
        #[cfg(windows)]
        command.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 10"]);
        let mut child = command.spawn().unwrap();
        let owner = Owner::watch(child.id()).unwrap();
        assert!(!owner.cancelled());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(owner.cancelled());
    }
}
