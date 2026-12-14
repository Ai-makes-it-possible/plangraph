//! Restore inherited cache permissions inside a Windows checkout owned by this process.

use crate::{
    cleanup_policy::Policy, host_command, work_disks, workspace_launch::git_worktree_path,
};
use std::{fs, io, os::windows::fs::MetadataExt, path::Path, process::Command, time::Duration};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

/// Treat reparse points as boundaries, including directory junctions.
fn is_reparse(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Reset a cache subtree without handing recursive traversal to the ACL tool.
fn restore_cache(path: &Path) -> io::Result<()> {
    let mut pending = vec![path.to_path_buf()];
    while let Some(entry) = pending.pop() {
        let meta = entry.symlink_metadata()?;
        if is_reparse(&meta) {
            continue;
        }
        host_command::output(
            Command::new("icacls.exe")
                .arg(&entry)
                .args(["/reset", "/L", "/Q"]),
            Duration::from_secs(10),
        )?;
        if meta.is_dir() {
            for child in fs::read_dir(entry)? {
                pending.push(child?.path());
            }
        }
    }
    Ok(())
}

/// Repair the checkout's pytest cache once the writer has stopped.
pub fn restore_managed_cache_acl(path: &Path) -> io::Result<()> {
    let resolved = match path.canonicalize() {
        Ok(resolved) => git_worktree_path(&resolved),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if git_worktree_path(path) != resolved {
        return Ok(());
    }
    let path = resolved;
    let managed = work_disks::configured_roots().any(|root| {
        path.strip_prefix(root).is_ok_and(|relative| {
            let parts: Vec<_> = relative.iter().collect();
            parts.len() == 3
                && parts[1]
                    .to_str()
                    .and_then(work_disks::CheckoutKind::parse)
                    .is_some()
        })
    });
    if !managed {
        return Ok(());
    }
    let cache = path.join(".pytest_cache");
    match cache.symlink_metadata() {
        Ok(meta) if meta.is_dir() && !is_reparse(&meta) => {
            Policy::load()?.check(&path, None)?;
            restore_cache(&cache)
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_acl_restores_access_to_a_denied_pytest_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join(".pytest_cache");
        fs::create_dir(&cache).unwrap();
        fs::write(cache.join("nodeids"), b"fixture").unwrap();
        let identity = host_command::output(
            Command::new("whoami.exe").args(["/user", "/fo", "csv", "/nh"]),
            Duration::from_secs(10),
        )
        .unwrap();
        let sid = String::from_utf8(identity).unwrap();
        let sid = sid.trim().rsplit(',').next().unwrap().trim_matches('"');
        assert!(sid.starts_with("S-1-"));
        host_command::output(
            Command::new("icacls.exe")
                .arg(&cache)
                .arg("/deny")
                .arg(format!("*{sid}:(RD)")),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(
            fs::read_dir(&cache).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        restore_cache(&cache).unwrap();
        fs::remove_dir_all(cache).unwrap();
    }
}
