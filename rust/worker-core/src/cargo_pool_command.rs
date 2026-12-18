//! Build resources shared by commands using a Cargo target pool.
use crate::cargo_build_target::native_directory;
use crate::cargo_cache::try_exclusive_lease;
use crate::rust_build::BuildMode;
use std::{fs, io, path::Path, process::Command};

/// The effective CPU count of this process, including the host's affinity restrictions.
pub fn host_cores() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get())
}

/// Give a build its share of cores under the current leases, including shared use of
/// the primary. Take the sample at spawn time so newly acquired slots affect later commands.
/// Builds running now on the pool of `primary`: its slots and run targets under an exclusive lease.
pub fn busy_slots(primary: &Path) -> io::Result<usize> {
    let mut busy = usize::from(try_exclusive_lease(&native_directory(primary)?)?.is_none());
    let root = native_directory(&super::pool_root(primary)?)?;
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(busy),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let slot = name
            .to_str()
            .is_some_and(|name| name.starts_with("slot-") && !name.contains('.'));
        if !(slot || crate::cargo_run_target::is_run_target_name(&name)) {
            continue;
        }
        let kind = entry.file_type()?;
        if (kind.is_dir() || kind.is_symlink())
            && try_exclusive_lease(&native_directory(&entry.path())?)?.is_none()
        {
            busy += 1;
        }
    }
    Ok(busy)
}

/// Configure a build using the admitted pool's job budget and the caller's reuse mode.
pub fn configure_build_command(
    command: &mut Command,
    primary: &Path,
    cores: usize,
    job_limit: Option<usize>,
    mode: BuildMode,
) -> io::Result<()> {
    let busy = busy_slots(primary)?;
    let settings = crate::rust_build::RustBuild::current();
    let mut jobs = settings.jobs(cores, busy);
    if let Some(limit) = job_limit {
        jobs = jobs.min(limit).max(1);
    }
    match mode {
        BuildMode::Writer => settings.apply(command, jobs),
        BuildMode::Suite => settings.apply_suite(command, jobs),
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: the child only changes its own priority using async-signal-safe libc calls.
        unsafe {
            command.pre_exec(|| {
                let priority = libc::getpriority(libc::PRIO_PROCESS, 0).max(10);
                if libc::setpriority(libc::PRIO_PROCESS, 0, priority) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    Ok(())
}
