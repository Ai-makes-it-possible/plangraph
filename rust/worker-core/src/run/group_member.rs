//! A Linux process identity pinned across the last authority check and signal.
use super::group_unix::parse_process_stat;
use std::{
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

/// The identity and process group a signal must still match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Member {
    pub pid: u32,
    pub start_time: u64,
    pub group: u32,
}

/// Own a pidfd so identity reuse can never redirect a signal.
pub(crate) struct PinnedMember {
    fd: OwnedFd,
    member: Member,
}

impl PinnedMember {
    /// Open the kernel reference and verify it denotes the observed identity.
    pub(crate) fn open(member: Member) -> io::Result<Self> {
        if member.pid <= 1 || member.pid > i32::MAX as u32 {
            return Err(io::Error::other("invalid process identity"));
        }
        // SAFETY: pidfd_open takes a PID and flags.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, member.pid as libc::c_int, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful pidfd_open returned a new descriptor owned by this call.
        let fd = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
        let pinned = Self { fd, member };
        pinned.verify()?;
        Ok(pinned)
    }

    /// Require the same PID, start ticks and group after pinning.
    fn verify(&self) -> io::Result<()> {
        let stat = fs::read_to_string(format!("/proc/{}/stat", self.member.pid))?;
        if parse_process_stat(&stat).is_some_and(|stat| {
            !stat.exited()
                && stat.pid == self.member.pid
                && stat.group == self.member.group
                && stat.start == self.member.start_time
        }) {
            Ok(())
        } else {
            Err(io::Error::other("process identity or group changed"))
        }
    }

    /// Send through the pinned identity after checking current group membership.
    pub(crate) fn send(&self, signal: i32) -> io::Result<()> {
        self.verify()?;
        // SAFETY: pidfd_send_signal takes a live descriptor, signal and null siginfo.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.fd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Treat a readable pidfd as confirmation the particular pinned identity exited.
    pub(crate) fn exited(&self) -> io::Result<bool> {
        let mut event = libc::pollfd {
            fd: self.fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll receives a valid single-element buffer and zero timeout.
        if unsafe { libc::poll(&mut event, 1, 0) } < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(event.revents & libc::POLLIN != 0)
        }
    }
}

/// Signal one verified member through the Linux pidfd API.
pub fn signal_member(member: &Member, signal: i32) -> bool {
    PinnedMember::open(*member)
        .and_then(|pinned| pinned.send(signal))
        .is_ok()
}
