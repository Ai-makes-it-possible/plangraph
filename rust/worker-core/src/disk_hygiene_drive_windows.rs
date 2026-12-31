//! Recognize Windows storage in the WSL mount namespace.
use std::{
    io,
    path::{Path, PathBuf},
};

/// Find the containing Windows volume. A 9p row must identify its attach name as DrvFS.
pub(crate) fn windows_volume_at(table: &[u8], path: &Path) -> io::Result<Option<PathBuf>> {
    let rows = crate::proc_mounts::mount_filesystems(table)?;
    let Some(row) = crate::proc_mounts::mount_at(&rows, path) else {
        return Ok(None);
    };
    let windows = match row.kind {
        Some(b"drvfs") => true,
        Some(b"9p") => {
            let index = rows
                .iter()
                .position(|candidate| std::ptr::eq(candidate, row));
            let mut lines = table
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty());
            index
                .and_then(|index| lines.nth(index))
                .and_then(|line| {
                    line.split(|byte| *byte == b' ')
                        .skip_while(|field| *field != b"-")
                        .nth(3)
                })
                .is_some_and(|options| {
                    options.split(|byte| *byte == b',').any(|option| {
                        option == b"aname=drvfs" || option.starts_with(b"aname=drvfs;")
                    })
                })
        }
        _ => false,
    };
    Ok(windows.then(|| row.mount.point.clone()))
}
