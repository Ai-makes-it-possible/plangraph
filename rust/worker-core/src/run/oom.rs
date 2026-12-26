//! Child-side OOM policy: only async-signal-safe syscalls after fork.
use std::{ffi::CStr, io};

pub(super) const DENIED: &[u8] = b"{\"plangraph_oom\":{\"event\":\"oom_score_adj_denied\"}}\n";

pub(super) fn tolerate(error: io::Error, report: impl FnOnce(&[u8])) -> io::Result<()> {
    if matches!(error.raw_os_error(), Some(libc::EACCES | libc::EPERM)) {
        report(DENIED);
        Ok(())
    } else {
        report(b"{\"plangraph_oom\":{\"event\":\"oom_score_adj_failed\"}}\n");
        Ok(())
    }
}

/// Raise the score in `path` to the work score, and report on standard error where the system
/// refuses. The run starts either way.
pub(crate) fn adjust(path: &CStr) -> io::Result<()> {
    raise(path).or_else(|error| {
        tolerate(error, |event| {
            // SAFETY: the buffer outlives the call.
            unsafe { libc::write(2, event.as_ptr().cast(), event.len()) };
        })
    })
}

/// The work score as the kernel reads it, built at compile time: a child between fork and
/// exec may not allocate.
const SCORE: [u8; 3] = {
    let score = crate::priority::WORK_OOM_SCORE;
    assert!(score >= 100 && score <= 999);
    [
        b'0' + (score / 100) as u8,
        b'0' + (score / 10 % 10) as u8,
        b'0' + (score % 10) as u8,
    ]
};

/// Raise the score, never lower it. It is opened for writing only when it has to change.
fn raise(path: &CStr) -> io::Result<()> {
    let open = |flags| {
        // SAFETY: path is a terminated string that outlives the call.
        let fd = unsafe { libc::open(path.as_ptr(), flags) };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(fd)
        }
    };
    let fd = open(libc::O_RDONLY)?;
    let mut buf = [0u8; 32];
    // SAFETY: fd is open and the buffer has the length that is passed.
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    let read = if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        std::str::from_utf8(&buf[..n as usize])
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .filter(|s| (-1000..=1000).contains(s))
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))
    };
    // SAFETY: fd is open and closed once.
    unsafe { libc::close(fd) };
    if read? >= crate::priority::WORK_OOM_SCORE {
        return Ok(());
    }
    let fd = open(libc::O_WRONLY)?;
    // SAFETY: fd is open and the buffer has the length that is passed.
    let written = match unsafe { libc::write(fd, SCORE.as_ptr().cast(), SCORE.len()) } {
        3 => Ok(()),
        -1 => Err(io::Error::last_os_error()),
        _ => Err(io::Error::from_raw_os_error(libc::EIO)),
    };
    // SAFETY: fd is open and closed once.
    unsafe { libc::close(fd) };
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn denial_is_recorded_in_runner_envelope() {
        for errno in [libc::EACCES, libc::EPERM] {
            let mut event = Vec::new();
            tolerate(io::Error::from_raw_os_error(errno), |s| event.extend(s)).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&event).unwrap();
            assert_eq!(value["plangraph_oom"]["event"], "oom_score_adj_denied");
        }
    }
    #[test]
    fn other_errors_are_reported_without_blocking_spawn() {
        for errno in [libc::EINVAL, libc::EIO, libc::ENOENT] {
            let mut event = Vec::new();
            tolerate(io::Error::from_raw_os_error(errno), |s| event.extend(s)).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&event).unwrap();
            assert_eq!(value["plangraph_oom"]["event"], "oom_score_adj_failed");
        }
    }
    /// A sandbox may not allow the write; a process that already has the score needs none.
    #[test]
    fn a_score_that_is_high_enough_is_not_opened_for_writing() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no arguments. Root may write whatever the mode says.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score");
        let cpath = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        std::fs::write(&path, "800").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert!(raise(&cpath).is_ok());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&path, "100").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(
            raise(&cpath).unwrap_err().raw_os_error(),
            Some(libc::EACCES)
        );
    }
    #[test]
    fn injected_scores_never_lower_or_write_unknown_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score");
        let cpath = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        for (before, after) in [("100", "500"), ("800", "800"), ("", ""), ("bad", "bad")] {
            std::fs::write(&path, before).unwrap();
            assert!(adjust(&cpath).is_ok());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
        }
    }
}
