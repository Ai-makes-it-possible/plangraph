//! The folders a build writes: whose they must be, and how they are removed again.

use super::jail::Failure;
use crate::live_page::web_release::TEMPORARY;
use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

/// Refuse what stands where npm may write unless it is a real folder of `account`. Nothing
/// there is accepted: the folder is made next.
pub(super) fn refuse_foreign(path: &Path, account: u32) -> Result<(), Failure> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() && found.uid() == account => Ok(()),
        Ok(_) => Err(Failure::Host(format!(
            "{name} is a link or no folder of the account"
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Failure::Host(format!(
            "{name} cannot be checked ({})",
            error.kind()
        ))),
    }
}

/// Remove a folder a build wrote. The build may have taken the owner's rights away, so they are
/// given back first, to real folders only and never through a link.
pub(super) fn discard(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_file(path);
    }
    let mut folders = vec![path.to_owned()];
    while let Some(folder) = folders.pop() {
        // What fails here shows when the folder is removed.
        if let Ok(found) = fs::symlink_metadata(&folder) {
            let mode = found.permissions().mode();
            let _ = fs::set_permissions(&folder, fs::Permissions::from_mode(mode | 0o700));
        }
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(entry.path());
            }
        }
    }
    fs::remove_dir_all(path)
}

/// Discard, and only say so when something stays: a leftover must not stop a publication.
pub(super) fn discard_or_report(path: &Path) {
    match discard(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            eprintln!(
                "live-page: warning: cannot remove {name} ({})",
                error.kind()
            );
        }
        _ => {}
    }
}

/// Remove what stopped runs and builds left in the cache.
pub(super) fn sweep(cache: &Path) -> io::Result<()> {
    for entry in fs::read_dir(cache)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(TEMPORARY) {
            discard_or_report(&entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_another_account_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        // SAFETY: geteuid cannot fail.
        let account = unsafe { libc::geteuid() };
        assert!(refuse_foreign(folder.path(), account).is_ok());
        assert!(refuse_foreign(folder.path(), account.wrapping_add(1)).is_err());
    }
}
