/// Give registration fixtures the same host-relative cutoff as Python's local adapter.
#[cfg(target_os = "linux")]
pub(crate) fn local_cutoff(seconds: f64) -> f64 {
    let mut tick = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes to this initialized, writable timespec.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut tick) },
        0
    );
    std::time::Duration::new(tick.tv_sec as u64, tick.tv_nsec as u32).as_secs_f64() + seconds
}
