//! Process cwd and reference discovery for path-only callers.
use super::*;
use std::path::PathBuf;
/// Fail closed for every visible process, regardless of proc inode owner.
/// Non-dumpable processes can have root-owned proc inodes even for this user.
pub fn processes_direct() -> io::Result<(Vec<std::path::PathBuf>, bool)> {
    scan_process_paths(Path::new("/proc"), false)
}
/// Includes files and executables even when a process has changed its working directory.
pub fn process_references_direct() -> io::Result<(Vec<std::path::PathBuf>, bool)> {
    scan_process_paths(Path::new("/proc"), true)
}

/// Process names that mark a running build.
const BUILD_TOOLS: [&str; 11] = [
    "cargo", "rustc", "rustdoc", "cc", "gcc", "clang", "ld", "npm", "make", "cmake", "ninja",
];

pub(super) fn scan_process_paths(
    root: &Path,
    references: bool,
) -> io::Result<(Vec<std::path::PathBuf>, bool)> {
    scan_paths(root, references, false).map(|(paths, building, _)| (paths, building))
}

/// Collect the legacy helper paths and the number of processes missing evidence.
pub fn observable_process_paths(references: bool) -> io::Result<(Vec<PathBuf>, bool, usize)> {
    scan_paths(Path::new("/proc"), references, true)
}

/// Collect each PID independently when the helper is running without elevated privileges.
fn scan_paths(
    root: &Path,
    references: bool,
    partial: bool,
) -> io::Result<(Vec<PathBuf>, bool, usize)> {
    let mut cwds = Vec::new();
    let mut skipped = 0;
    let mut building = false;
    for path in process_dirs(root)? {
        let path = path?;
        let mut missing = false;
        let mut check = |error: io::Error| {
            if partial
                && (error.kind() == io::ErrorKind::PermissionDenied
                    || error.raw_os_error() == Some(libc::ESRCH))
            {
                missing = true;
                Ok(())
            } else if vanished(&error) {
                Ok(())
            } else {
                Err(error)
            }
        };
        match fs::read_to_string(path.join("comm")) {
            Ok(name) => building |= BUILD_TOOLS.contains(&name.trim()),
            Err(error) => check(error)?,
        }
        push_process_path(&path.join("cwd"), &mut cwds).or_else(&mut check)?;
        if references {
            push_process_path(&path.join("exe"), &mut cwds).or_else(&mut check)?;
            push_process_path(&path.join("root"), &mut cwds).or_else(&mut check)?;
            match fs::read_dir(path.join("fd")) {
                Ok(fds) => {
                    for fd in fds {
                        match fd {
                            Ok(fd) => {
                                push_process_path(&fd.path(), &mut cwds).or_else(&mut check)?
                            }
                            Err(error) => check(error)?,
                        }
                    }
                }
                Err(error) => check(error)?,
            }
        }
        skipped += usize::from(missing);
    }
    Ok((cwds, building, skipped))
}

pub(super) fn process_dirs(
    root: &Path,
) -> io::Result<impl Iterator<Item = io::Result<std::path::PathBuf>>> {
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

fn push_process_path(path: &Path, output: &mut Vec<std::path::PathBuf>) -> io::Result<()> {
    match fs::read_link(path) {
        Ok(target) if target.is_absolute() => output.push(target),
        Err(error) => return Err(error),
        _ => {}
    }
    Ok(())
}

/// `PG_PROCESS_INVENTORY=reader` takes the inventory from the process reader alone, never from `/proc`:
/// fixtures that must not see the host's own builds set it; the default is the scan with the reader as
/// its fallback when `/proc` entries are unreadable.
pub(super) fn reader_only() -> bool {
    std::env::var_os("PG_PROCESS_INVENTORY").is_some_and(|value| value == "reader")
}

pub fn processes() -> io::Result<(Vec<std::path::PathBuf>, bool)> {
    if reader_only() {
        return read_processes(&[]);
    }
    resolve_processes(processes_direct(), || read_processes(&[]))
}

pub fn process_references() -> io::Result<(Vec<std::path::PathBuf>, bool)> {
    if reader_only() {
        return read_processes(&["--references"]);
    }
    resolve_processes(process_references_direct(), || {
        read_processes(&["--references"])
    })
}

fn read_processes(args: &[&str]) -> io::Result<(Vec<std::path::PathBuf>, bool)> {
    let bytes = process_reader_output(&process_reader(), args, std::time::Duration::from_secs(30))?;
    #[derive(serde::Deserialize)]
    struct Rows(Vec<PathBuf>, bool, #[serde(default)] usize);
    let Rows(paths, building, unreadable) =
        serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if unreadable != 0 {
        return Err(io::Error::other(format!(
            "{unreadable} unreadable processes"
        )));
    }
    let rows = (paths, building);
    if rows.0.iter().any(|p| !p.is_absolute()) {
        return Err(io::Error::other("invalid process path"));
    }
    Ok(rows)
}

pub(super) fn process_reader() -> std::path::PathBuf {
    std::env::var_os("PG_PROCESS_CWD_READER")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local/bin/pg-process-cwds"))
        })
        .unwrap_or_default()
}

fn process_reader_output(
    reader: &Path,
    args: &[&str],
    timeout: std::time::Duration,
) -> io::Result<Vec<u8>> {
    crate::host_command::output(process_reader_command(reader)?.args(args), timeout)
}

/// Construct the read-only probe command from an absolute path.
pub(super) fn process_reader_command(reader: &Path) -> io::Result<std::process::Command> {
    if !reader.is_absolute() {
        return Err(io::Error::other("process reader must be absolute"));
    }
    Ok(std::process::Command::new(reader))
}
