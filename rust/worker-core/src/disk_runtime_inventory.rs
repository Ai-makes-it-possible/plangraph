//! Bounded process evidence for disk hygiene.
use super::*;
use crate::disk_hygiene::{invalid_inventory, HygieneInventory};
use crate::private_targets::process_cargo_path;
use std::{
    cell::RefCell,
    ffi::OsStr,
    os::{
        fd::{AsRawFd, RawFd},
        unix::ffi::OsStrExt,
    },
    time::{Duration, Instant},
};

#[path = "disk_runtime_inventory_paths.rs"]
mod paths;
#[cfg(test)]
pub(super) use paths::place;
use paths::{foreign_mounts, insert_link};
#[path = "disk_runtime_observable.rs"]
mod observable;
use observable::{observable_owner, observe, record_unreadable, scan_maps};
#[path = "disk_runtime_process_policy.rs"]
mod process_policy;
use process_policy::{classify_unreadable, process_identity};
pub(crate) use process_policy::{process_stat, ProcStat};

// The optional helper receives the exact descriptor numbers held by its parent.
const CLEANUP_FD_ENV: &str = "PG_HYGIENE_PARENT_FD";
thread_local! {
    static CLEANUP_FDS: RefCell<Vec<RawFd>> = const { RefCell::new(Vec::new()) };
}

struct IgnoredFds {
    pid: String,
    numbers: Vec<String>,
}

impl IgnoredFds {
    /// Identify cleanup descriptors by their owner PID and their exact numbers.
    fn new(pid: u32, numbers: &[RawFd]) -> Self {
        Self {
            pid: pid.to_string(),
            numbers: numbers.iter().map(ToString::to_string).collect(),
        }
    }
}

/// Omit only the cleaner's held directories and locks for the duration of a nested scan.
pub(crate) fn with_cleanup_fds<'a, T>(
    files: impl IntoIterator<Item = &'a fs::File>,
    scan: impl FnOnce() -> T,
) -> T {
    struct Restore(usize);
    impl Drop for Restore {
        /// Remove the descriptors added by this scope.
        fn drop(&mut self) {
            CLEANUP_FDS.with_borrow_mut(|fds| fds.truncate(self.0));
        }
    }
    let _restore = CLEANUP_FDS.with_borrow_mut(|fds| {
        let restore = Restore(fds.len());
        fds.extend(files.into_iter().map(AsRawFd::as_raw_fd));
        restore
    });
    scan()
}

/// Bound each operation by the cleanup pass deadline.
fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

/// Load the common observable evidence for cleanup callers outside the timer.
pub fn hygiene_references(deadline: Instant) -> io::Result<HygieneInventory> {
    let rows = hygiene_cleanup_references(deadline)?;
    rows.report_unreadable();
    Ok(rows)
}

/// Collect the timer's inventory for its structured report.
pub fn hygiene_cleanup_references(deadline: Instant) -> io::Result<HygieneInventory> {
    hygiene_cleanup_references_from(Path::new("/proc"), deadline)
}

/// Apply the timer's process policy to a supplied proc filesystem.
pub fn hygiene_cleanup_references_from(
    root: &Path,
    deadline: Instant,
) -> io::Result<HygieneInventory> {
    if reader_only() {
        return read_hygiene_processes(&process_reader(), deadline);
    }
    scan_hygiene_processes(root, deadline)
}

/// Emit the same observable inventory in the unprivileged helper.
pub fn hygiene_references_direct() -> io::Result<HygieneInventory> {
    let parent_fds = std::env::var(CLEANUP_FD_ENV).ok().and_then(|value| {
        value
            .split(',')
            .map(str::parse)
            .collect::<Result<Vec<_>, _>>()
            .ok()
    });
    // SAFETY: getppid takes no arguments.
    let ignored = parent_fds.map(|fds| IgnoredFds::new(unsafe { libc::getppid() } as u32, &fds));
    scan_processes(
        Path::new("/proc"),
        Instant::now() + Duration::from_secs(30),
        ignored.as_ref(),
    )
}

/// Read and validate a versioned hygiene reply from an absolute user binary path.
pub fn read_hygiene_processes(reader: &Path, deadline: Instant) -> io::Result<HygieneInventory> {
    let mut command = process_reader_command(reader)?;
    command
        .arg("--hygiene-references")
        .env_remove(CLEANUP_FD_ENV);
    CLEANUP_FDS.with_borrow(|fds| {
        if !fds.is_empty() {
            let numbers: Vec<_> = fds.iter().map(ToString::to_string).collect();
            command.env(CLEANUP_FD_ENV, numbers.join(","));
        }
    });
    let output =
        crate::host_command::capture_before(&mut command, Duration::from_secs(30), Some(deadline))?;
    if !output.status.success() {
        return Err(hygiene_reader_exit(&output));
    }
    let rows = HygieneInventory::decode(&output.stdout).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "process reader incompatible: expected --hygiene-references version 1 ({error})"
            ),
        )
    })?;
    remaining(deadline)?;
    Ok(rows)
}

/// Name known helper failures without copying arbitrary stderr into the report.
fn hygiene_reader_exit(output: &std::process::Output) -> io::Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.lines().any(|line| {
        line.starts_with("usage: pg-process-cwds ") && !line.contains("--hygiene-references")
    }) {
        return io::Error::new(
            io::ErrorKind::InvalidData,
            "process reader incompatible: --hygiene-references is unsupported",
        );
    }
    let errno = stderr.lines().find_map(|line| {
        let (_, suffix) = line
            .strip_prefix("process inventory: ")?
            .rsplit_once(" (os error ")?;
        suffix.strip_suffix(')')?.parse::<i32>().ok()
    });
    let reason = errno.map_or_else(
        || output.status.to_string(),
        |code| io::Error::from_raw_os_error(code).to_string(),
    );
    io::Error::other(format!(
        "process reader --hygiene-references failed: {reason}"
    ))
}

/// Collect readable evidence from each process independently within the caller's budget.
pub(super) fn scan_hygiene_processes(
    root: &Path,
    deadline: Instant,
) -> io::Result<HygieneInventory> {
    let ignored = CLEANUP_FDS.with_borrow(|fds| IgnoredFds::new(std::process::id(), fds));
    scan_processes(root, deadline, Some(&ignored))
}

/// Inspect processes while ignoring only the designated descriptor held by the cleaner.
fn scan_processes(
    root: &Path,
    deadline: Instant,
    ignored: Option<&IgnoredFds>,
) -> io::Result<HygieneInventory> {
    let mut rows = HygieneInventory::default();
    for pid in process_dirs(root)? {
        remaining(deadline)?;
        if let Some(row) = scan_pid(&pid?, deadline, ignored)? {
            rows.merge(row);
        }
    }
    remaining(deadline)?;
    Ok(rows)
}

/// One process's cwd, open files, root, executable and Cargo target settings; `None` when
/// the process vanished or its pid was reused during the read.
fn scan_pid(
    pid: &Path,
    deadline: Instant,
    ignored: Option<&IgnoredFds>,
) -> io::Result<Option<HygieneInventory>> {
    let mut row = HygieneInventory::default();
    let unreadable = std::cell::Cell::new(false);
    let start = match observe(process_identity(pid), &unreadable)? {
        Some(None) => return Ok(None),
        start => start.flatten(),
    };
    let name = observe(fs::read_to_string(pid.join("comm")), &unreadable)?;
    let scanned = (|| {
        let foreign = observe(foreign_mounts(pid), &unreadable)?.flatten();
        let foreign = foreign.as_ref();
        for name in ["cwd", "root", "exe"] {
            let paths = if name == "cwd" {
                &mut row.cwds
            } else {
                &mut row.open_paths
            };
            observe(
                insert_link(&pid.join(name), paths, foreign, true),
                &unreadable,
            )?;
        }
        let link = |path: &Path, paths: &mut _| {
            observe(insert_link(path, paths, foreign, false), &unreadable).map(drop)
        };
        if let Some(fds) = observe(fs::read_dir(pid.join("fd")), &unreadable)? {
            let ignored = ignored.filter(|entry| pid.file_name() == Some(OsStr::new(&entry.pid)));
            for fd in fds {
                remaining(deadline)?;
                match fd {
                    Ok(fd)
                        if ignored.is_some_and(|entry| {
                            entry
                                .numbers
                                .iter()
                                .any(|number| fd.file_name() == OsStr::new(number))
                        }) => {}
                    Ok(fd) => link(&fd.path(), &mut row.open_paths)?,
                    Err(error) if vanished(&error) => continue,
                    Err(error) => {
                        observe::<()>(Err(error), &unreadable)?;
                    }
                }
            }
        }
        observe(scan_maps(pid, deadline, &mut row, foreign), &unreadable)?;
        let mut add_target = |value: &[u8]| {
            let target = process_cargo_path(pid, Path::new(OsStr::from_bytes(value)));
            if let Some(target) = observe(target, &unreadable)? {
                row.cargo_targets
                    .insert(target.into_os_string().into_encoded_bytes());
            }
            Ok::<_, io::Error>(())
        };
        if name
            .as_ref()
            .is_some_and(|name| matches!(name.trim(), "cargo" | "rustc"))
        {
            let command = observe(fs::read(pid.join("cmdline")), &unreadable)?;
            if let Some(value) = command
                .as_deref()
                .and_then(crate::disk_pressure::explicit_cargo_target)
            {
                add_target(value)?;
            }
        }
        let environ = observe(fs::read(pid.join("environ")), &unreadable)?.unwrap_or_default();
        for field in environ.split(|byte| *byte == 0) {
            remaining(deadline)?;
            if let Some(value) = field
                .strip_prefix(b"CARGO_TARGET_DIR=")
                .or_else(|| field.strip_prefix(b"CARGO_BUILD_TARGET_DIR="))
                .filter(|value| !value.is_empty())
            {
                add_target(value)?;
            }
        }
        Ok(())
    })();
    let mut owner = unreadable.get().then(|| observable_owner(pid)).flatten();
    let mut after = observe(process_identity(pid), &unreadable);
    if matches!(after, Ok(None)) && owner.is_none() {
        // The final stat can be the first failed read. Probe ownership, then check for exit
        // or PID reuse again before keeping any evidence from this entry.
        owner = observable_owner(pid);
        after = observe(process_identity(pid), &unreadable);
    }
    match (after, scanned) {
        (Ok(Some(None)), _) => Ok(None),
        (Ok(Some(Some(ref task))), _)
            if start
                .as_ref()
                .is_some_and(|start| start.stat.started != task.stat.started) =>
        {
            Ok(None)
        }
        (_, Err(error)) | (Err(error), _) => Err(error),
        (Ok(after), Ok(())) => {
            row.building = name
                .as_ref()
                .is_some_and(|name| BUILD_TOOLS.contains(&name.trim()));
            if unreadable.get() {
                let after = after.flatten();
                let Some(classification) = classify_unreadable(
                    pid,
                    owner,
                    start.as_ref().zip(after.as_ref()),
                    deadline,
                    &mut row,
                )?
                else {
                    return Ok(None);
                };
                let name = after.or(start).map(|task| task.name).or(name);
                record_unreadable(pid, name, classification, &mut row);
            }
            Ok(Some(row))
        }
    }
}

#[cfg(test)]
#[path = "disk_runtime_uid_tests.rs"]
mod uid_tests;
