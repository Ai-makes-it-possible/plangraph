//! Bounded process evidence for disk hygiene.
use super::*;
use crate::disk_hygiene::{invalid_inventory, HygieneInventory};
use crate::private_targets::process_cargo_path;
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    time::{Duration, Instant},
};

#[path = "disk_runtime_inventory_paths.rs"]
mod paths;
#[cfg(test)]
pub(super) use paths::place;
use paths::{foreign_mounts, insert_link};
#[path = "disk_runtime_observable.rs"]
mod observable;
use observable::{observe, record_unreadable, scan_maps};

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
    scan_hygiene_processes(Path::new("/proc"), Instant::now() + Duration::from_secs(30))
}

/// Read and validate a versioned hygiene reply from an absolute user binary path.
pub fn read_hygiene_processes(reader: &Path, deadline: Instant) -> io::Result<HygieneInventory> {
    let output = crate::host_command::capture(
        process_reader_command(reader)?.arg("--hygiene-references"),
        remaining(deadline)?.min(Duration::from_secs(30)),
    )?;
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

/// Identify the live userspace process, ignoring kernel threads and exited tasks.
fn start_time(pid: &Path) -> io::Result<Option<u64>> {
    Ok(process_stat(pid)?.map(|stat| stat.started))
}

/// Collect readable evidence from each process independently within the caller's budget.
pub(super) fn scan_hygiene_processes(
    root: &Path,
    deadline: Instant,
) -> io::Result<HygieneInventory> {
    let mut rows = HygieneInventory::default();
    for pid in process_dirs(root)? {
        remaining(deadline)?;
        if let Some(row) = scan_pid(&pid?, deadline)? {
            rows.merge(row);
        }
    }
    remaining(deadline)?;
    Ok(rows)
}

/// One process's cwd, open files, root, executable and Cargo target settings; `None` when
/// the process vanished or its pid was reused during the read.
fn scan_pid(pid: &Path, deadline: Instant) -> io::Result<Option<HygieneInventory>> {
    let mut row = HygieneInventory::default();
    let unreadable = std::cell::Cell::new(false);
    let start = match observe(start_time(pid), &unreadable)? {
        Some(None) => return Ok(None),
        start => start.flatten(),
    };
    let name = observe(fs::read_to_string(pid.join("comm")), &unreadable)?;
    let scanned = (|| {
        let foreign = observe(foreign_mounts(pid), &unreadable)?.flatten();
        let foreign = foreign.as_ref();
        let link = |path: &Path, paths: &mut _| {
            observe(insert_link(path, paths, foreign), &unreadable).map(drop)
        };
        link(&pid.join("cwd"), &mut row.cwds)?;
        for name in ["root", "exe"] {
            link(&pid.join(name), &mut row.open_paths)?;
        }
        if let Some(fds) = observe(fs::read_dir(pid.join("fd")), &unreadable)? {
            for fd in fds {
                remaining(deadline)?;
                match fd {
                    Ok(fd) => link(&fd.path(), &mut row.open_paths)?,
                    Err(error) if vanished(&error) => continue,
                    Err(error) => {
                        observe::<()>(Err(error), &unreadable)?;
                    }
                }
            }
        }
        match scan_maps(pid, deadline, &mut row, foreign) {
            Err(error) if vanished(&error) => (),
            result => {
                observe(result, &unreadable)?;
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
                let target = process_cargo_path(pid, Path::new(OsStr::from_bytes(value)));
                if let Some(target) = observe(target, &unreadable)? {
                    row.cargo_targets
                        .insert(target.into_os_string().into_encoded_bytes());
                }
            }
        }
        Ok(())
    })();
    let after = observe(start_time(pid), &unreadable);
    match (after, scanned) {
        (Ok(Some(None)), _) => Ok(None),
        (Ok(Some(time)), _) if start.is_some() && time != start => Ok(None),
        (_, Err(error)) | (Err(error), _) => Err(error),
        (Ok(_), Ok(())) => {
            if unreadable.get() {
                record_unreadable(pid, name, &mut row);
            } else {
                row.building = name
                    .as_ref()
                    .is_some_and(|name| BUILD_TOOLS.contains(&name.trim()));
            }
            Ok(Some(row))
        }
    }
}

#[cfg(test)]
#[path = "disk_runtime_uid_tests.rs"]
mod uid_tests;
