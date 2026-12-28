//! Per-process diagnostics and positive evidence for unprivileged cleanup.
use super::{paths, process_policy::Unreadable, remaining, HygieneInventory};
use std::{cell::Cell, ffi::OsStr, fs, io, os::unix::ffi::OsStrExt, path::Path, time::Instant};

/// Keep collecting other process fields after a local read failure.
pub(super) fn observe<T>(result: io::Result<T>, unreadable: &Cell<bool>) -> io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() != io::ErrorKind::TimedOut => {
            unreadable.set(true);
            Ok(None)
        }
        result => result.map(Some),
    }
}

/// The effective UID in proc status also identifies a nondumpable task.
pub(super) fn observable_owner(pid: &Path) -> Option<u32> {
    let status = fs::read(pid.join("status")).ok()?;
    let row = status
        .split(|&byte| byte == b'\n')
        .find_map(|line| line.strip_prefix(b"Uid:"))?;
    std::str::from_utf8(row)
        .ok()?
        .split_ascii_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// Record the unreadable PID, its short name and the evidence that can exempt it.
pub(super) fn record_unreadable(
    pid: &Path,
    name: Option<String>,
    classification: Unreadable,
    row: &mut HygieneInventory,
) {
    if let Some(id) = pid.file_name().and_then(OsStr::to_str) {
        let name = name.map_or_else(
            || "unknown".into(),
            |name| {
                name.trim()
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(64)
                    .collect()
            },
        );
        match classification {
            Unreadable::Blocking => {
                row.blocking_processes.insert(id.to_owned());
                row.own_processes_complete = Some(false);
            }
            Unreadable::Foreign => {
                row.foreign_unreadable_processes.insert(id.to_owned());
            }
            Unreadable::SessionHelper | Unreadable::Scoped => {
                row.scoped_unreadable_processes.insert(id.to_owned());
            }
        }
        row.unreadable_processes.insert(id.to_owned(), name);
    }
}

/// Hold mapped files even after the process has closed their descriptors.
pub(super) fn scan_maps(
    pid: &Path,
    deadline: Instant,
    row: &mut HygieneInventory,
    foreign: Option<&paths::Foreign>,
) -> io::Result<()> {
    use std::io::BufRead as _;
    let maps = io::BufReader::new(fs::File::open(pid.join("maps"))?);
    for line in maps.split(b'\n') {
        remaining(deadline)?;
        let line = line?;
        let mut fields = line.splitn(6, |b| *b == b' ');
        let range = fields.next().unwrap_or_default();
        let Some(path) = fields.nth(4) else { continue };
        let path = path.trim_ascii_start();
        if !path.starts_with(b"/") {
            continue;
        }
        let name = Path::new(OsStr::from_bytes(path));
        let map = pid.join("map_files").join(OsStr::from_bytes(range));
        if let Ok(paths) = paths::place(name, fs::metadata(map).ok().as_ref(), foreign) {
            row.open_paths.extend(paths);
        }
        // Readable names remain positive evidence when map_files requires capabilities.
        paths::retain_visible_name(&mut row.open_paths, name);
    }
    Ok(())
}
