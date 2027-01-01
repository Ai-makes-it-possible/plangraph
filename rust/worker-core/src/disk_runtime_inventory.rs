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
    path::PathBuf,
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

// The optional helper receives the exact descriptor numbers held by its parent.
const CLEANUP_FD_ENV: &str = "PG_HYGIENE_PARENT_FD";
const ARGUMENTS_ENV: &str = "PG_HYGIENE_ABSOLUTE_ARGUMENTS";
const OVERFLOW_FIELD_BYTES: usize = b",\"argument_overflow\":true".len();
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
    let roots = std::env::var_os(ARGUMENTS_ENV)
        .map(|value| {
            std::env::split_paths(&value)
                .filter(|path| path.is_absolute())
                .collect::<Vec<_>>()
        })
        .filter(|roots| !roots.is_empty());
    scan_processes(
        Path::new("/proc"),
        Instant::now() + Duration::from_secs(30),
        ignored.as_ref(),
        roots.as_deref(),
    )
}

/// Request process argument paths scoped to the configured scheduled writer roots.
pub(crate) fn scheduled_cargo_references(
    deadline: Instant,
    roots: &[PathBuf],
) -> io::Result<HygieneInventory> {
    if reader_only() {
        return read_hygiene_reply(&process_reader(), deadline, Some(roots));
    }
    let ignored = CLEANUP_FDS.with_borrow(|fds| IgnoredFds::new(std::process::id(), fds));
    scan_processes(Path::new("/proc"), deadline, Some(&ignored), Some(roots))
}

/// Read and validate a versioned hygiene reply from an absolute user binary path.
pub fn read_hygiene_processes(reader: &Path, deadline: Instant) -> io::Result<HygieneInventory> {
    read_hygiene_reply(reader, deadline, None)
}

/// Keep existing helper calls on version 1 and allow an older helper to ignore the request.
fn read_hygiene_reply(
    reader: &Path,
    deadline: Instant,
    roots: Option<&[PathBuf]>,
) -> io::Result<HygieneInventory> {
    let mut command = process_reader_command(reader)?;
    command
        .arg("--hygiene-references")
        .env_remove(CLEANUP_FD_ENV)
        .env_remove(ARGUMENTS_ENV);
    if let Some(roots) = roots {
        command.env(
            ARGUMENTS_ENV,
            std::env::join_paths(roots).map_err(io::Error::other)?,
        );
    }
    CLEANUP_FDS.with_borrow(|fds| {
        if !fds.is_empty() {
            let numbers: Vec<_> = fds.iter().map(ToString::to_string).collect();
            command.env(CLEANUP_FD_ENV, numbers.join(","));
        }
    });
    let limit = crate::host_command::DEFAULT_CAPTURE_LIMIT;
    let output = if roots.is_some() {
        crate::host_command::isolate_git(&mut command);
        crate::host_command::capture_with_environment_limit_until(
            &mut command,
            deadline.min(Instant::now() + Duration::from_secs(30)),
            limit + OVERFLOW_FIELD_BYTES,
        )?
    } else {
        crate::host_command::capture_before(&mut command, Duration::from_secs(30), Some(deadline))?
    };
    if !output.status.success() {
        return Err(hygiene_reader_exit(&output));
    }
    let rows = HygieneInventory::decode(&output.stdout).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("process reader incompatible: invalid --hygiene-references reply ({error})"),
        )
    })?;
    if output.stdout.len() > limit && !rows.argument_overflow {
        return Err(io::Error::other("command output too large"));
    }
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

pub(crate) struct ProcStat {
    pub(crate) state: u8,
    pub(crate) parent: u32,
    pub(crate) started: u64,
}

/// Read the identity and parent of a live userspace task from its proc entry.
pub(crate) fn process_stat(pid: &Path) -> io::Result<Option<ProcStat>> {
    let stat = match fs::read(pid.join("stat")) {
        Ok(stat) => stat,
        Err(error) if vanished(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let field = stat.rsplit(|b| *b == b')').next().unwrap();
    let mut fields = std::str::from_utf8(field)
        .map_err(|_| invalid_inventory())?
        .split_ascii_whitespace();
    // An unreaped zombie has no cwd, descriptors or environment to protect.
    let state = fields
        .next()
        .filter(|field| field.len() == 1)
        .ok_or_else(invalid_inventory)?
        .as_bytes()[0];
    if matches!(state, b'Z' | b'X' | b'x') {
        return Ok(None);
    }
    let parent = fields
        .next()
        .and_then(|field| field.parse().ok())
        .ok_or_else(invalid_inventory)?;
    // Linux PF_KTHREAD from field 9 of /proc/PID/stat.
    let flags = fields
        .nth(4)
        .and_then(|field| field.parse::<u32>().ok())
        .ok_or_else(invalid_inventory)?;
    if flags & 0x0020_0000 != 0 {
        return Ok(None);
    }
    let started = fields
        .nth(12)
        .and_then(|field| field.parse().ok())
        .ok_or_else(invalid_inventory)?;
    Ok(Some(ProcStat {
        state,
        parent,
        started,
    }))
}

/// Identify session helpers from visible proc names, owners and parent relationships.
fn session_helper(pid: &Path, name: Option<&str>, stat: Option<ProcStat>, uid: u32) -> bool {
    let name = name.map(str::trim);
    if name == Some("ssh-agent") {
        return stat.is_some();
    }
    let parent = match (name, stat) {
        (Some("(sd-pam)" | "sshd" | "sshd-session"), Some(stat)) if stat.parent != 0 => {
            pid.with_file_name(stat.parent.to_string())
        }
        _ => return false,
    };
    let parent_name = fs::read_to_string(parent.join("comm")).ok();
    let parent_name = parent_name.as_deref().map(str::trim);
    match name {
        Some("(sd-pam)") => {
            parent_name == Some("systemd") && observable_owner(&parent) == Some(uid)
        }
        _ => {
            matches!(parent_name, Some("sshd" | "sshd-session"))
                && observable_owner(&parent) == Some(0)
        }
    }
}

/// Collect readable evidence from each process independently within the caller's budget.
pub(super) fn scan_hygiene_processes(
    root: &Path,
    deadline: Instant,
) -> io::Result<HygieneInventory> {
    let ignored = CLEANUP_FDS.with_borrow(|fds| IgnoredFds::new(std::process::id(), fds));
    scan_processes(root, deadline, Some(&ignored), None)
}

/// Inspect processes while ignoring only the designated descriptor held by the cleaner.
fn scan_processes(
    root: &Path,
    deadline: Instant,
    ignored: Option<&IgnoredFds>,
    roots: Option<&[PathBuf]>,
) -> io::Result<HygieneInventory> {
    let mut rows = HygieneInventory::default();
    let local_mounts = roots
        .map(|_| crate::proc_mounts::read(Path::new("/proc/self")))
        .transpose()?
        .map(|mounts| (mounts.clone(), mounts));
    for pid in process_dirs(root)? {
        remaining(deadline)?;
        if let Some(row) = scan_pid(&pid?, deadline, ignored, local_mounts.as_ref())? {
            rows.merge(row);
        }
    }
    remaining(deadline)?;
    if let Some(roots) = roots {
        rows.finish_argument_scan(roots)?;
        remaining(deadline)?;
    }
    Ok(rows)
}

/// Collect one process's references, skipping it if it vanished or its PID was reused.
fn scan_pid(
    pid: &Path,
    deadline: Instant,
    ignored: Option<&IgnoredFds>,
    argument_mounts: Option<&paths::Foreign>,
) -> io::Result<Option<HygieneInventory>> {
    let mut row = HygieneInventory::default();
    let unreadable = std::cell::Cell::new(false);
    let start = match observe(process_stat(pid), &unreadable)? {
        Some(None) => return Ok(None),
        start => start.flatten().map(|stat| stat.started),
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
        let cargo = name
            .as_ref()
            .is_some_and(|name| matches!(name.trim(), "cargo" | "rustc"));
        let command = observe(fs::read(pid.join("cmdline")), &unreadable)?;
        if let Some(mounts) = argument_mounts {
            for value in command
                .as_deref()
                .unwrap_or_default()
                .split(|&byte| byte == 0)
            {
                remaining(deadline)?;
                paths::record_argument(pid, value, &mut row, foreign.or(Some(mounts)));
            }
        }
        let mut add_target = |value: &[u8]| {
            let target = process_cargo_path(pid, Path::new(OsStr::from_bytes(value)));
            if let Some(target) = observe(target, &unreadable)? {
                row.cargo_targets
                    .insert(target.into_os_string().into_encoded_bytes());
            }
            Ok::<_, io::Error>(())
        };
        // A path named on any command line, bare or after an `=`, is a reference to it.
        for path in command.iter().flat_map(|bytes| command_paths(bytes)) {
            row.open_paths.insert(path.to_vec());
        }
        if cargo {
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
    let owner = unreadable.get().then(|| observable_owner(pid)).flatten();
    let after = observe(process_stat(pid), &unreadable);
    match (after, scanned) {
        (Ok(Some(None)), _) => Ok(None),
        (Ok(Some(Some(ref stat))), _) if start.is_some_and(|time| time != stat.started) => Ok(None),
        (_, Err(error)) | (Err(error), _) => Err(error),
        (Ok(after), Ok(())) => {
            row.building = name
                .as_ref()
                .is_some_and(|name| BUILD_TOOLS.contains(&name.trim()));
            if unreadable.get() {
                // SAFETY: geteuid has no preconditions.
                let uid = unsafe { libc::geteuid() };
                let foreign = owner.is_some_and(|owner| owner != uid);
                let session = owner == Some(uid)
                    && start.is_some()
                    && session_helper(pid, name.as_deref(), after.flatten(), uid);
                let blocks = !foreign && !session;
                record_unreadable(pid, name, blocks, foreign, &mut row);
                row.own_processes_complete = Some(!blocks);
            }
            Ok(Some(row))
        }
    }
}

/// The absolute paths of one command line: each argument, and the part of one after its `=`.
/// Arguments with a `..` part are no usable reference and left out.
fn command_paths(command: &[u8]) -> impl Iterator<Item = &[u8]> {
    command
        .split(|byte| *byte == 0)
        .flat_map(|argument| {
            let value = argument
                .iter()
                .position(|byte| *byte == b'=')
                .map(|at| &argument[at + 1..]);
            [Some(argument), value]
        })
        .flatten()
        .filter(|path| {
            path.starts_with(b"/")
                && Path::new(OsStr::from_bytes(path))
                    .components()
                    .all(|part| part != std::path::Component::ParentDir)
        })
}

#[cfg(test)]
#[path = "disk_runtime_uid_tests.rs"]
mod uid_tests;
