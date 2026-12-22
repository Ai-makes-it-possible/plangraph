//! Compatibility projections for process cwd and reference callers.
use super::*;
use std::{path::PathBuf, time::Duration};

/// Legacy path replies retain their shape for explicitly configured readers.
type ProcessPaths = (Vec<PathBuf>, bool, usize);

/// Process names that mark a running build.
pub(super) const BUILD_TOOLS: [&str; 11] = [
    "cargo", "rustc", "rustdoc", "cc", "gcc", "clang", "ld", "npm", "make", "cmake", "ninja",
];

/// Read the observable working directories and build flag.
pub fn processes_direct() -> io::Result<(Vec<PathBuf>, bool)> {
    observable_process_paths(false).map(|(paths, building, _)| (paths, building))
}

/// Read the observable working directories, held files and allocated targets.
pub fn process_references_direct() -> io::Result<(Vec<PathBuf>, bool)> {
    observable_process_paths(true).map(|(paths, building, _)| (paths, building))
}

/// Project the shared process inventory onto the helper's legacy wire format.
pub fn observable_process_paths(references: bool) -> io::Result<ProcessPaths> {
    scan_process_paths(Path::new("/proc"), references)
}

/// Read all observable paths for cache cleanup, including files and Cargo allocations.
pub fn processes() -> io::Result<(Vec<PathBuf>, bool)> {
    if reader_only() {
        return read_processes(&[]);
    }
    process_references_direct()
}

/// Read all observable paths for checkout cleanup.
pub fn process_references() -> io::Result<(Vec<PathBuf>, bool)> {
    if reader_only() {
        return read_processes(&["--references"]);
    }
    process_references_direct()
}

/// Project the Linux scanner's evidence without requiring every PID to be readable.
#[cfg(target_os = "linux")]
pub(super) fn scan_process_paths(root: &Path, references: bool) -> io::Result<ProcessPaths> {
    let inventory =
        hygiene::scan_hygiene_processes(root, std::time::Instant::now() + Duration::from_secs(30))?;
    inventory.report_unreadable();
    let paths = if references {
        inventory.references().map(Path::to_path_buf).collect()
    } else {
        inventory
            .working_directories()
            .map(Path::to_path_buf)
            .collect()
    };
    Ok((
        paths,
        inventory.building,
        inventory.unreadable_processes.len(),
    ))
}

/// Preserve proc-compatible cwd and file discovery on other Unix platforms.
#[cfg(not(target_os = "linux"))]
pub(super) fn scan_process_paths(root: &Path, references: bool) -> io::Result<ProcessPaths> {
    let mut paths = Vec::new();
    let mut building = false;
    let mut unreadable = 0;
    for pid in process_dirs(root)? {
        let pid = pid?;
        let mut missing = false;
        match fs::read_to_string(pid.join("comm")) {
            Ok(name) => building |= BUILD_TOOLS.contains(&name.trim()),
            Err(error) => missing |= !vanished(&error),
        }
        let mut inspect = |link| match fs::read_link(link) {
            Ok(path) if path.is_absolute() => paths.push(path),
            Err(error) => missing |= !vanished(&error),
            _ => {}
        };
        inspect(pid.join("cwd"));
        if references {
            inspect(pid.join("exe"));
            inspect(pid.join("root"));
            match fs::read_dir(pid.join("fd")) {
                Ok(entries) => {
                    for entry in entries {
                        if let Ok(entry) = entry {
                            inspect(entry.path());
                        }
                    }
                }
                Err(error) => missing |= !vanished(&error),
            }
        }
        unreadable += usize::from(missing);
    }
    Ok((paths, building, unreadable))
}

/// Yield numeric proc entries, keeping failures of the directory enumeration visible.
pub(super) fn process_dirs(root: &Path) -> io::Result<impl Iterator<Item = io::Result<PathBuf>>> {
    Ok(fs::read_dir(root)?.filter_map(|entry| {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => return Some(Err(error)),
        };
        let numeric = entry
            .file_name()
            .as_encoded_bytes()
            .iter()
            .all(u8::is_ascii_digit);
        numeric.then(|| Ok(entry.path()))
    }))
}

/// A configured reader can provide a fixture or another observable proc view.
pub(super) fn reader_only() -> bool {
    std::env::var_os("PG_PROCESS_INVENTORY").is_some_and(|value| value == "reader")
}

/// Load the configured legacy protocol with optional unreadable counts.
fn read_processes(args: &[&str]) -> io::Result<(Vec<PathBuf>, bool)> {
    let bytes = crate::host_command::output(
        process_reader_command(&process_reader())?.args(args),
        Duration::from_secs(30),
    )?;
    let (paths, building, unreadable) = decode_legacy_paths(&bytes)?;
    if unreadable != 0 {
        eprintln!(
            "process inventory: {unreadable} unreadable processes reported by configured reader"
        );
    }
    Ok((paths, building))
}

/// Accept both the original two fields and the observable helper's count.
pub(super) fn decode_legacy_paths(bytes: &[u8]) -> io::Result<ProcessPaths> {
    #[derive(serde::Deserialize)]
    struct Rows(Vec<PathBuf>, bool, #[serde(default)] usize);
    let Rows(paths, building, unreadable) =
        serde_json::from_slice(bytes).map_err(io::Error::other)?;
    if paths.iter().any(|p| !p.is_absolute()) {
        return Err(io::Error::other("invalid process path"));
    }
    Ok((paths, building, unreadable))
}

/// Resolve the explicit reader or the user release binary.
pub(super) fn process_reader() -> PathBuf {
    std::env::var_os("PG_PROCESS_CWD_READER")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local/bin/pg-process-cwds"))
        })
        .unwrap_or_default()
}

/// Construct the read-only probe command from an absolute path.
pub(super) fn process_reader_command(reader: &Path) -> io::Result<std::process::Command> {
    if !reader.is_absolute() {
        return Err(io::Error::other("process reader must be absolute"));
    }
    Ok(std::process::Command::new(reader))
}
