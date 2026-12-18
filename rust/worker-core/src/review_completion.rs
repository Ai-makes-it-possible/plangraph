//! Launch a review finisher without keeping the caller's pipes or process group open.
use std::{
    ffi::OsStr,
    io,
    process::{Command, Stdio},
};

pub const GRACE_SECONDS: f64 = 600.0;

pub fn live(status: &str) -> bool {
    matches!(status, "queued" | "running")
}

pub fn start(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command.spawn()?;
    Ok(())
}
/// Determine whether the review owner may finish cleanup after its monitor stops.
pub fn cleanup_owner_can_finish(role: &str, job_status: &str, cancelled: &std::path::Path) -> bool {
    role == "review"
        && (job_status == "cancelled"
            || (matches!(job_status, "completed" | "timeout" | "timed_out") && cancelled.is_file()))
}
