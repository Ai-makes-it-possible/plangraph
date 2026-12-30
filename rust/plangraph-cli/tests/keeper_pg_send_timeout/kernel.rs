//! Read back the forwarded timeout from a private, unbound Linux TCP socket.
use std::{
    io,
    mem::size_of,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    ptr,
};

/// Apply the connector's option and ask the kernel for the value without connecting.
pub(super) fn readback(requested: libc::c_int) -> io::Result<libc::c_int> {
    // SAFETY: socket creates an unbound descriptor with no peer, listener, or traffic.
    let fd = unsafe {
        libc::socket(
            libc::AF_INET,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
            libc::IPPROTO_TCP,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: socket returned a new descriptor and ownership is transferred once.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    // A nonzero starting value makes a dropped explicit zero observable too.
    set(&socket, 31_000)?;
    set(&socket, requested)?;
    let size = size_of::<libc::c_int>() as libc::socklen_t;
    let mut length = size;
    let mut actual: libc::c_int = -1;
    // SAFETY: the output buffer holds an integer, and the descriptor remains owned.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_USER_TIMEOUT,
            ptr::from_mut(&mut actual).cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    assert_eq!(length, size, "TCP_USER_TIMEOUT option width");
    Ok(actual)
}

/// Set the option on this test's socket only.
fn set(socket: &OwnedFd, timeout: libc::c_int) -> io::Result<()> {
    // SAFETY: the kernel reads one initialized integer from a live borrow.
    let result = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_USER_TIMEOUT,
            ptr::from_ref(&timeout).cast(),
            size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
