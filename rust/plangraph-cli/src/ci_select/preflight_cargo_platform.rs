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
    #[cfg(target_os = "linux")]
    pid: libc::pid_t,
    #[cfg(target_os = "linux")]
    start: Option<u64>,
    #[cfg(windows)]
    process: std::os::windows::io::OwnedHandle,
    #[cfg(all(unix, not(target_os = "linux")))]
    process: unix_owner::Process,
}

impl Owner {
    pub(super) fn watch(pid: u32) -> io::Result<Self> {
        if pid == 0 || pid > i32::MAX as u32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid preflight caller pid",
            ));
        }
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                pid: pid as libc::pid_t,
                start: linux_start(pid),
            })
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        {
            unix_owner::Process::watch(pid).map(|process| Self { process })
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
        self.process.exited()
    }

    #[cfg(windows)]
    fn exited(&self) -> bool {
        windows::exited(&self.process)
    }
}

/// A one-shot exit or a permanent poll failure retires the watch. Retry interrupted polls.
#[cfg(any(
    test,
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
fn poll_exit(exited: &std::cell::Cell<bool>, poll: impl FnOnce() -> io::Result<bool>) -> bool {
    if exited.get() {
        return true;
    }
    let observed = poll().unwrap_or_else(|error| error.kind() != io::ErrorKind::Interrupted);
    exited.set(observed);
    observed
}

#[cfg(all(unix, not(target_os = "linux")))]
mod unix_owner {
    use std::io;

    #[cfg(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    pub(super) use kqueue::Process;

    #[cfg(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    mod kqueue {
        use super::super::poll_exit;
        use super::io;
        use std::{
            cell::Cell,
            os::fd::{AsRawFd, FromRawFd, OwnedFd},
            ptr,
        };

        pub(in super::super) struct Process {
            queue: Option<OwnedFd>,
            exited: Cell<bool>,
        }

        impl Process {
            pub(in super::super) fn watch(pid: u32) -> io::Result<Self> {
                // SAFETY: kqueue has no arguments and returns a newly owned descriptor.
                let fd = unsafe { libc::kqueue() };
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: the descriptor is owned, with its lifetime guarded from here on.
                let queue = unsafe { OwnedFd::from_raw_fd(fd) };
                // SAFETY: setting FD_CLOEXEC on our open descriptor needs no pointer.
                if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: zero is valid for the unused kevent fields on the supported BSD ABIs.
                let mut watch: libc::kevent = unsafe { std::mem::zeroed() };
                watch.ident = pid as _;
                watch.filter = libc::EVFILT_PROC;
                watch.flags = libc::EV_ADD | libc::EV_ONESHOT;
                watch.fflags = libc::NOTE_EXIT;
                // SAFETY: watch contains one registration and the output list is empty.
                let status =
                    unsafe { libc::kevent(fd, &watch, 1, ptr::null_mut(), 0, ptr::null()) };
                if status < 0 {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() != Some(libc::ESRCH) {
                        return Err(error);
                    }
                    return Ok(Self {
                        queue: None,
                        exited: Cell::new(true),
                    });
                }
                Ok(Self {
                    queue: Some(queue),
                    exited: Cell::new(false),
                })
            }

            /// Poll the single registered exit event without blocking the supervisor.
            pub(in super::super) fn exited(&self) -> bool {
                poll_exit(&self.exited, || {
                    let Some(queue) = &self.queue else {
                        return Ok(true);
                    };
                    let timeout = libc::timespec {
                        tv_sec: 0,
                        tv_nsec: 0,
                    };
                    let mut event = std::mem::MaybeUninit::<libc::kevent>::uninit();
                    // SAFETY: the kernel can write one event; timeout is a zero-duration poll.
                    let status = unsafe {
                        libc::kevent(
                            queue.as_raw_fd(),
                            ptr::null(),
                            0,
                            event.as_mut_ptr(),
                            1,
                            &timeout,
                        )
                    };
                    if status < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(status > 0)
                })
            }
        }
    }

    #[cfg(not(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    )))]
    pub(super) struct Process;

    #[cfg(not(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    )))]
    impl Process {
        pub(super) fn watch(_: u32) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "preflight cannot watch a caller on this host",
            ))
        }
        pub(super) fn exited(&self) -> bool {
            true
        }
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

    /// Exercise the kqueue poll decision on hosts without kqueue.
    #[test]
    fn owner_exit_poll_retries_interruption_and_remembers_exit() {
        use std::cell::Cell;

        let exited = Cell::new(false);
        assert!(!poll_exit(&exited, || Ok(false)));
        assert!(!poll_exit(&exited, || Err(
            io::ErrorKind::Interrupted.into()
        )));
        assert!(poll_exit(&exited, || Ok(true)));
        assert!(poll_exit(&exited, || panic!(
            "the one-shot exit was already observed"
        )));

        let exited = Cell::new(false);
        assert!(poll_exit(&exited, || Err(io::ErrorKind::BrokenPipe.into())));
        assert!(poll_exit(&exited, || panic!(
            "the watch already failed closed"
        )));
    }

    #[test]
    fn owner_watch_cancels_before_the_same_process_is_reaped() {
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
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !owner.cancelled() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(owner.cancelled());
        child.wait().unwrap();
    }
}
