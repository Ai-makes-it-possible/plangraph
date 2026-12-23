//! Put a test thread at a starting priority from which only a launch hook takes a child to
//! its class: nice 0 to 5 and I/O best-effort level 0.

/// Lower or keep the calling thread's priority values as above. Where the host refuses, name the
/// test and return false; in CI that is a failure, so the door is never passed unseen. A runner on
/// a computer of the fleet works at build priority and only names the test.
pub fn start_at_normal_priority(test: &str) -> bool {
    // SAFETY: the calls take plain integers and change only the calling thread.
    let current = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    let allowed = unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, current.clamp(0, 5)) == 0
            && libc::syscall(libc::SYS_ioprio_set, 1, 0, 2 << 13) == 0
    };
    if !allowed {
        let why = format!(
            "{test}: this host does not allow a parent at nice 0 to 5 with best-effort 0 \
             I/O (the test runner is at nice {current})"
        );
        let own = std::env::var_os("RUNNER_ENVIRONMENT").is_some_and(|r| r == "self-hosted");
        assert!(own || std::env::var_os("CI").is_none(), "{why}");
        eprintln!("SKIPPED {why}");
    }
    allowed
}
