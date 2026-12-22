//! The folders a build writes: whose they must be, and how they are removed again.

use super::jail::{self, Failure};
use crate::live_page::web_release::TEMPORARY;
use std::{fs, io, os::unix::fs::MetadataExt, path::Path, time::Duration};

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

/// One repair of rights may take this long.
const GIVE_BACK_LIMIT: Duration = Duration::from_secs(60);

/// Remove a folder a build wrote. The build may have taken the owner's rights away, so they are
/// given back first, in the jail: a walk on the host could follow a link that a process of the
/// build, still ending, puts in the place of a folder.
pub(super) fn discard(bwrap: &Path, path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_file(path);
    }
    let folder = fs::canonicalize(path)?;
    let mut chmod = jail::give_back(bwrap, &folder);
    let repair = jail::outcome(&mut chmod, "chmod", GIVE_BACK_LIMIT);
    // What the jail said matters only when the folder then stays.
    fs::remove_dir_all(folder).map_err(|error| match repair {
        Ok(()) => error,
        Err(said) => {
            let kind = error.kind();
            let text = format!(
                "the folder cannot be removed ({kind}); \
                 giving its rights back failed as well: {said}"
            );
            io::Error::new(kind, text)
        }
    })
}

/// Discard, and only say so when something stays: a leftover must not stop a publication.
pub(super) fn discard_or_report(bwrap: &Path, path: &Path) {
    match discard(bwrap, path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            eprintln!("live-page: warning: cannot remove {name}: {error}");
        }
        _ => {}
    }
}

/// Remove what stopped runs and builds left in the cache.
pub(super) fn sweep(bwrap: &Path, cache: &Path) -> io::Result<()> {
    for entry in fs::read_dir(cache)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(TEMPORARY) {
            discard_or_report(bwrap, &entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_folder_of_another_account_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        // SAFETY: geteuid cannot fail.
        let account = unsafe { libc::geteuid() };
        assert!(refuse_foreign(folder.path(), account).is_ok());
        assert!(refuse_foreign(folder.path(), account.wrapping_add(1)).is_err());
    }

    #[test]
    fn a_removal_that_fails_by_itself_is_not_blamed_on_the_jail() {
        let scratch = tempfile::tempdir().unwrap();
        let bwrap = scratch.path().join("broken-bwrap");
        pg_worker_core::executable_test_support::write_executable(
            bwrap.clone(),
            "#!/bin/sh\necho 'bwrap: setting up uid map: Permission denied' >&2\nexit 1\n",
        );
        let parent = scratch.path().join("parent");
        fs::create_dir_all(parent.join("open")).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
        let outcome = discard(&bwrap, &parent.join("open"));
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            outcome.unwrap_err().to_string(),
            "the folder cannot be removed (permission denied); \
             giving its rights back failed as well: \
             bwrap: setting up uid map: Permission denied"
        );
    }
}
