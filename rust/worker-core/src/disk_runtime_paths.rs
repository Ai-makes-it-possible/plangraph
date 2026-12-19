//! Working directories and file references used by the sweep and the process reader.
use super::resolve_processes;
#[cfg(target_os = "linux")]
use crate::disk_hygiene::HygieneInventory;
#[cfg(target_os = "linux")]
use std::time::Instant;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

/// Process names that mark a running build.
const BUILD_TOOLS: [&str; 11] = [
    "cargo", "rustc", "rustdoc", "cc", "gcc", "clang", "ld", "npm", "make", "cmake", "ninja",
];

/// Path references, whether a build was observed, and the number of omitted processes.
#[derive(serde::Deserialize, serde::Serialize)]
pub struct ProcessPathRows(pub Vec<PathBuf>, pub bool, #[serde(default)] pub usize);

impl ProcessPathRows {
    /// Return the original two-field protocol used for cwd-only reads.
    pub fn into_legacy(self) -> (Vec<PathBuf>, bool) {
        (self.0, self.1)
    }
}

/// Fail closed for every visible process, even when its proc inode has a different owner.
pub fn processes_direct() -> io::Result<(Vec<PathBuf>, bool)> {
    scan_process_paths(Path::new("/proc"), false)
}

/// Include files and executables even when a process has changed its working directory.
pub fn process_references_direct() -> io::Result<(Vec<PathBuf>, bool)> {
    scan_process_paths(Path::new("/proc"), true)
}

/// Probe the cwd of each visible process, omitting PIDs the reader cannot inspect.
pub fn process_cwd_rows() -> io::Result<ProcessPathRows> {
    scan_process_rows(Path::new("/proc"), false, true)
}

/// Probe cwd, executable, root and open descriptors for the unprivileged reader.
pub fn process_reference_rows() -> io::Result<ProcessPathRows> {
    scan_process_rows(Path::new("/proc"), true, true)
}

/// Preserve permission failures in the direct scan so callers can fall back to the reader.
pub(super) fn scan_process_paths(
    root: &Path,
    references: bool,
) -> io::Result<(Vec<PathBuf>, bool)> {
    scan_process_rows(root, references, false).map(ProcessPathRows::into_legacy)
}

/// Collect complete path rows, discarding any paths already read for an omitted process.
pub(super) fn scan_process_rows(
    root: &Path,
    references: bool,
    skip_unreadable: bool,
) -> io::Result<ProcessPathRows> {
    let mut rows = ProcessPathRows(Vec::new(), false, 0);
    for pid in process_dirs(root)? {
        let previous = rows.0.len();
        if let Err(error) = scan_pid(&pid?, references, &mut rows) {
            if !(vanished(&error) || skip_unreadable && unreadable_process(&error)) {
                return Err(error);
            }
            rows.0.truncate(previous);
            rows.2 += 1;
        }
    }
    Ok(rows)
}

/// Collect the paths of one process and retain its observed build activity.
fn scan_pid(pid: &Path, references: bool, rows: &mut ProcessPathRows) -> io::Result<()> {
    let name = fs::read_to_string(pid.join("comm"))?;
    rows.1 |= BUILD_TOOLS.contains(&name.trim());
    push_process_path(&pid.join("cwd"), &mut rows.0)?;
    if references {
        push_process_path(&pid.join("exe"), &mut rows.0)?;
        push_process_path(&pid.join("root"), &mut rows.0)?;
        for fd in fs::read_dir(pid.join("fd"))? {
            match fd {
                Ok(fd) => push_process_path(&fd.path(), &mut rows.0)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

/// Yield each numeric proc entry, preserving directory iteration errors.
pub(super) fn process_dirs(root: &Path) -> io::Result<impl Iterator<Item = io::Result<PathBuf>>> {
    Ok(fs::read_dir(root)?.filter_map(|entry| {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => return Some(Err(error)),
        };
        let name = entry.file_name();
        let numeric = name.as_encoded_bytes().iter().all(u8::is_ascii_digit);
        numeric.then(|| Ok(entry.path()))
    }))
}

/// Ignore non-path links and missing entries, such as a descriptor closed during enumeration.
fn push_process_path(path: &Path, output: &mut Vec<PathBuf>) -> io::Result<()> {
    match fs::read_link(path) {
        Ok(target) if target.is_absolute() => output.push(target),
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    Ok(())
}

/// Recognize an exited process or an entry that disappeared while scanning proc.
pub(super) fn vanished(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

/// Linux reports denied access as either EACCES or EPERM.
pub(super) fn unreadable_process(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

/// Reader mode takes process evidence exclusively from the configured executable.
pub(super) fn reader_only() -> bool {
    std::env::var_os("PG_PROCESS_INVENTORY").is_some_and(|value| value == "reader")
}

/// Read process cwds directly or use the configured reader.
pub fn processes() -> io::Result<(Vec<PathBuf>, bool)> {
    if reader_only() {
        return read_processes(&[]);
    }
    resolve_processes(processes_direct(), || read_processes(&[]))
}

/// Read process path references directly or use the configured reader.
pub fn process_references() -> io::Result<(Vec<PathBuf>, bool)> {
    if reader_only() {
        return read_processes(&["--references"]);
    }
    resolve_processes(process_references_direct(), || {
        read_processes(&["--references"])
    })
}

/// Read the helper's path tuple and preserve the caller-facing paths and build flag.
fn read_processes(args: &[&str]) -> io::Result<(Vec<PathBuf>, bool)> {
    let bytes = crate::host_command::output(
        process_reader_command(&process_reader()?)?.args(args),
        Duration::from_secs(30),
    )?;
    decode_process_rows(&bytes).map(ProcessPathRows::into_legacy)
}

/// Decode either the original two-field tuple or the tuple with an omitted-process count.
pub(super) fn decode_process_rows(bytes: &[u8]) -> io::Result<ProcessPathRows> {
    let rows: ProcessPathRows = serde_json::from_slice(bytes).map_err(io::Error::other)?;
    if rows.0.iter().any(|p| !p.is_absolute()) {
        return Err(io::Error::other("invalid process path"));
    }
    Ok(rows)
}

/// Use the absolute override or the binary installed by the user's host-sync.
pub(super) fn process_reader() -> io::Result<PathBuf> {
    if let Some(reader) = std::env::var_os("PG_PROCESS_CWD_READER") {
        return Ok(reader.into());
    }
    std::env::home_dir()
        .map(|home| home.join(".local/bin/pg-process-cwds"))
        .ok_or_else(|| io::Error::other("cannot find the home directory for the process reader"))
}

/// Construct the read-only probe command from an absolute path.
pub(super) fn process_reader_command(reader: &Path) -> io::Result<std::process::Command> {
    if !reader.is_absolute() {
        return Err(io::Error::other("process reader must be absolute"));
    }
    Ok(std::process::Command::new(reader))
}

#[cfg(target_os = "linux")]
/// Return the time left for the current process probe.
pub(super) fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

/// Reuse the first persistent reader failure for the duration of this invocation.
#[cfg(target_os = "linux")]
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

/// Read a versioned hygiene inventory within the deadline.
#[cfg(target_os = "linux")]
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
#[cfg(target_os = "linux")]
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
