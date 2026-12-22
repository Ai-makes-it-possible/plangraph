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

/// Bound each operation by the cleanup pass deadline.
fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

/// Obtain hygiene evidence from proc or the authoritative reader. If the reader fails,
/// preserve readable references and flag any resulting inventory as degraded.
pub fn hygiene_references(deadline: Instant) -> io::Result<HygieneInventory> {
    read_inventory(Path::new("/proc"), deadline, false)
}

/// Read disk hygiene evidence under the scope configured for the cleanup service.
pub fn hygiene_cleanup_references(deadline: Instant) -> io::Result<HygieneInventory> {
    hygiene_cleanup_references_from(Path::new("/proc"), deadline)
}

/// Resolve the service setting before scanning the supplied proc filesystem.
fn hygiene_cleanup_references_from(root: &Path, deadline: Instant) -> io::Result<HygieneInventory> {
    let single_user =
        std::env::var_os("PG_PROCESS_INVENTORY").is_some_and(|value| value == "own-user");
    read_inventory(root, deadline, single_user)
}

/// Prefer complete evidence, using the service's local fallback only after a reader failure.
fn read_inventory(
    root: &Path,
    deadline: Instant,
    single_user: bool,
) -> io::Result<HygieneInventory> {
    static READER_FAULT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if reader_only() {
        return read_hygiene_processes(&process_reader(), deadline);
    }

    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    resolve_hygiene(
        scan_hygiene_processes(root, deadline),
        || read_cached_hygiene_processes(&process_reader(), deadline, &READER_FAULT),
        || {
            if single_user {
                scan_single_user_processes(root, deadline, uid)
            } else {
                scan_degraded_processes(root, deadline, uid)
            }
        },
    )
}

/// Try the authoritative reader before relying on incomplete process evidence.
pub(super) fn resolve_hygiene(
    direct: io::Result<HygieneInventory>,
    reader: impl FnOnce() -> io::Result<HygieneInventory>,
    degraded: impl FnOnce() -> io::Result<HygieneInventory>,
) -> io::Result<HygieneInventory> {
    resolve_processes(direct, || {
        reader().or_else(|fault| {
            let mut rows = degraded().map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("process reader unavailable: {fault}; fallback: {error}"),
                )
            })?;
            if let Some(notice) = &mut rows.reader_notice {
                *notice = format!("{notice}; process reader unavailable: {fault}");
            } else {
                rows.degraded = Some(format!(
                    "process reader incompatible: {fault}; inventory may omit unreadable process references"
                ));
            }
            Ok(rows)
        })
    })
}

/// Read the hygiene inventory in the privileged, read-only helper.
pub fn hygiene_references_direct() -> io::Result<HygieneInventory> {
    scan_hygiene_processes(Path::new("/proc"), Instant::now() + Duration::from_secs(30))
}

pub(super) fn read_cached_hygiene_processes(
    reader: &Path,
    deadline: Instant,
    fault: &std::sync::OnceLock<String>,
) -> io::Result<HygieneInventory> {
    if let Some(error) = fault.get() {
        return Err(io::Error::other(error.clone()));
    }
    read_hygiene_processes(reader, deadline).inspect_err(|error| {
        if error.kind() != io::ErrorKind::TimedOut {
            let _ = fault.set(error.to_string());
        }
    })
}

pub(super) fn read_hygiene_processes(
    reader: &Path,
    deadline: Instant,
) -> io::Result<HygieneInventory> {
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

/// Collect process paths with the same bounded walk for both readers and all fallbacks.
fn scan_processes(
    root: &Path,
    deadline: Instant,
    scope: ScanScope,
) -> io::Result<HygieneInventory> {
    let mut rows = HygieneInventory::default();
    for pid in process_dirs(root)? {
        remaining(deadline)?;
        if let Some(row) = scan_pid(&pid?, deadline, scope)? {
            rows.merge(row);
        }
    }
    remaining(deadline)?;
    Ok(rows)
}

/// Require evidence for every visible process.
pub(super) fn scan_hygiene_processes(
    root: &Path,
    deadline: Instant,
) -> io::Result<HygieneInventory> {
    scan_processes(root, deadline, ScanScope::Complete)
}

#[derive(Clone, Copy)]
enum ScanScope {
    Complete,
    Conservative(u32),
    SingleUser(u32),
}

struct ProcessAccess {
    owned: bool,
    can_bypass_privacy: bool,
}

/// Determine how missing evidence from this process affects cleanup protections.
fn process_access(pid: &Path, uid: u32) -> io::Result<Option<ProcessAccess>> {
    let status = match fs::read_to_string(pid.join("status")) {
        Ok(status) => status,
        Err(error) if vanished(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let uids = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|line| line.split_whitespace().map(|id| id.parse().ok()).collect())
        .filter(|uids: &Vec<u32>| !uids.is_empty());
    let uids = uids
        .filter(|uids| uids.len() == 4)
        .ok_or_else(invalid_inventory)?;
    let permitted = status
        .lines()
        .find_map(|line| line.strip_prefix("CapPrm:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .ok_or_else(invalid_inventory)?;
    let override_access = (1 << 1) | (1 << 2); // CAP_DAC_OVERRIDE and CAP_DAC_READ_SEARCH.
    let setuid = 1 << 7; // CAP_SETUID.
    Ok(Some(ProcessAccess {
        owned: uids.contains(&uid),
        can_bypass_privacy: uids.contains(&0) || permitted & (override_access | setuid) != 0,
    }))
}

/// Retain readable foreign references, even when a later read of that PID is denied.
/// Count denied own-user rows so even owner-private paths retain their protection.
pub(super) fn scan_degraded_processes(
    root: &Path,
    deadline: Instant,
    uid: u32,
) -> io::Result<HygieneInventory> {
    scan_processes(root, deadline, ScanScope::Conservative(uid))
}

/// Require all own-UID paths and keep any readable foreign references on a single-user host.
fn scan_single_user_processes(
    root: &Path,
    deadline: Instant,
    uid: u32,
) -> io::Result<HygieneInventory> {
    let mut rows = scan_processes(root, deadline, ScanScope::SingleUser(uid))?;
    rows.reader_notice =
        Some("using own-user process inventory; foreign references may be unreadable".into());
    Ok(rows)
}

/// Continue probing a foreign process when this part of its evidence is inaccessible.
fn visible<T>(result: io::Result<T>, partial_foreign: bool) -> io::Result<Option<T>> {
    match result {
        Err(error)
            if partial_foreign
                && (error.kind() == io::ErrorKind::PermissionDenied || vanished(&error)) =>
        {
            Ok(None)
        }
        result => result.map(Some),
    }
}

/// One process's cwd, open files, root, executable and Cargo target settings; `None` when
/// the process vanished or its pid was reused during the read.
fn scan_pid(
    pid: &Path,
    deadline: Instant,
    scope: ScanScope,
) -> io::Result<Option<HygieneInventory>> {
    let mut row = HygieneInventory::default();
    let start = match start_time(pid) {
        Ok(Some(start)) => start,
        Ok(None) => return Ok(None),
        Err(error) => return partial_process(pid, scope, row, error),
    };
    let partial_foreign = match scope {
        ScanScope::SingleUser(uid) => match process_access(pid, uid)? {
            Some(access) => !access.owned,
            None => return Ok(None),
        },
        _ => false,
    };
    let scanned = (|| {
        let foreign = visible(foreign_mounts(pid), partial_foreign)?.flatten();
        let foreign = foreign.as_ref();
        let link = |path: &Path, paths: &mut _| {
            visible(
                insert_link(path, paths, foreign, partial_foreign),
                partial_foreign,
            )
            .map(drop)
        };
        link(&pid.join("cwd"), &mut row.cwds)?;
        for name in ["root", "exe"] {
            link(&pid.join(name), &mut row.open_paths)?;
        }
        if let Some(fds) = visible(fs::read_dir(pid.join("fd")), partial_foreign)? {
            for fd in fds {
                remaining(deadline)?;
                match fd {
                    Ok(fd) => link(&fd.path(), &mut row.open_paths)?,
                    Err(error) if vanished(&error) => continue,
                    Err(error) => return Err(error),
                }
            }
        }
        let environ = visible(fs::read(pid.join("environ")), partial_foreign)?.unwrap_or_default();
        for field in environ.split(|byte| *byte == 0) {
            remaining(deadline)?;
            if let Some(value) = field
                .strip_prefix(b"CARGO_TARGET_DIR=")
                .or_else(|| field.strip_prefix(b"CARGO_BUILD_TARGET_DIR="))
                .filter(|value| !value.is_empty())
            {
                let target = process_cargo_path(pid, Path::new(OsStr::from_bytes(value)));
                if let Some(target) = visible(target, partial_foreign)? {
                    row.cargo_targets
                        .insert(target.into_os_string().into_encoded_bytes());
                }
            }
        }
        Ok(())
    })();
    match (start_time(pid), scanned) {
        (Ok(time), _) if time != Some(start) => Ok(None),
        (_, Err(error)) | (Err(error), _) => partial_process(pid, scope, row, error),
        (Ok(_), Ok(())) => Ok(Some(row)),
    }
}

/// Keep any readable references when the fallback cannot inspect the whole process.
fn partial_process(
    pid: &Path,
    scope: ScanScope,
    mut row: HygieneInventory,
    error: io::Error,
) -> io::Result<Option<HygieneInventory>> {
    // Only the start-time check can establish that the process vanished.
    let ScanScope::Conservative(uid) = scope else {
        return Err(error);
    };
    if error.kind() != io::ErrorKind::PermissionDenied {
        return Err(error);
    }
    match process_access(pid, uid)? {
        Some(access) if access.can_bypass_privacy => Err(error),
        Some(access) => {
            row.unreadable_own_processes = usize::from(access.owned);
            Ok(Some(row))
        }
        None => Ok(None),
    }
}

#[cfg(test)]
#[path = "disk_runtime_uid_tests.rs"]
mod uid_tests;
