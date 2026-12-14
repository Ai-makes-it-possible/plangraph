//! Verify managed checkout roots on Windows fixed drives.
use std::{
    fs, io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT,
};

/// Verify containment and directory access for the drive's managed root.
pub(crate) fn checked_root(mount: &Path) -> io::Result<PathBuf> {
    let drive = crate::disk_runtime_windows::fixed_drive(mount)?;
    let root = super::worktree_root(&drive);
    let metadata = root.symlink_metadata()?;
    if !metadata.is_dir()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || root.canonicalize()? != root
    {
        return Err(io::Error::other("worktree root is outside its work volume"));
    }
    fs::OpenOptions::new()
        .read(true)
        .access_mode(FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&root)?;
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_work_mount_rejects_directories_before_probing_the_drive() {
        for path in ["D:", "D:/folder", "//server/share/", "../drive"] {
            let error = checked_root(Path::new(path)).unwrap_err();
            assert_eq!(
                error.to_string(),
                "expected a Windows drive root such as D:/"
            );
        }
    }
}
