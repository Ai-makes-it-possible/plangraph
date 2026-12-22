//! A pipe standing where a file must not be read.
use std::ffi::CString;
use std::fs;
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

fn name(path: &Path) -> CString {
    CString::new(path.as_os_str().as_bytes()).unwrap()
}

pub fn mkfifo(path: &Path) {
    // SAFETY: the name is a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(name(path).as_ptr(), 0o600) }, 0);
}

/// Open the write end without waiting; this succeeds only while a reader has the other end.
fn writer(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

/// Run `tick` to its end with a pipe at `path` and require that it never opened it. A watchdog
/// releases a tick that blocks on the pipe and records that it had to.
pub fn assert_never_opened(path: &Path, tick: impl FnOnce()) {
    mkfifo(path);
    // The watch sees every open, also a non-blocking one that leaves no other trace.
    // SAFETY: no pointers; the descriptor is owned below.
    let watch = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(watch >= 0);
    // SAFETY: the name is a NUL-terminated path and the descriptor was just checked.
    let added = unsafe { libc::inotify_add_watch(watch, name(path).as_ptr(), libc::IN_OPEN) };
    assert!(added >= 0);
    // SAFETY: nothing else owns the descriptor.
    let watch = fs::File::from(unsafe { OwnedFd::from_raw_fd(watch) });
    let (done, waiting) = mpsc::channel::<()>();
    let pipe = path.to_owned();
    let watchdog = std::thread::spawn(move || {
        let mut released = false;
        while waiting.recv_timeout(Duration::from_millis(50)) == Err(RecvTimeoutError::Timeout) {
            released |= writer(&pipe).is_ok();
        }
        released
    });
    tick();
    drop(done);
    assert!(!watchdog.join().unwrap(), "the tick blocked on the pipe");
    let mut events = [0_u8; 256];
    assert!((&watch).read(&mut events).is_err(), "the pipe was opened");
    assert_eq!(writer(path).unwrap_err().raw_os_error(), Some(libc::ENXIO));
}
